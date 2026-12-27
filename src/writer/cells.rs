//! In a table: what a click, a drag and the arrow keys do in its cells, and the commands on the
//! cells that are selected.

use super::{TableOp, WriterView, layout, render};
use crate::editor::core::{Pos, Selection, prev_grapheme, word_at};
use crate::editor::table_ops::{CellSel, CellSelKind};
use crate::model::{BlockId, BlockKind, Marks, Table, TableCell};
use gpui::*;

/// A line of text: its block and bytes there.
pub(super) type TextLine = (BlockId, usize, usize);
/// A table, a row and a column.
type At = (BlockId, usize, usize);

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Arrow { Left, Right, Up, Down }

impl WriterView {
    // ------------------------------------------------------------- pointing

    /// The caret position nearest to `p` in a cell, at the cell's end where this page has none of
    /// its text.
    pub(super) fn cell_pos(&self, cell: &render::CellHit, p: Point<Pixels>) -> Option<Pos> {
        let at = (cell.table, cell.row, cell.col);
        let off = |v: Pixels, a: Pixels, b: Pixels| f32::from((a - v).max(v - b)).max(0.);
        let far = |b: &Bounds<Pixels>| (off(p.y, b.top(), b.bottom()), off(p.x, b.left(), b.right()));
        let hits = self.line_hits.borrow();
        hits.iter().filter(|h| h.bounds.intersects(&cell.bounds) && self.core.cell_of(h.block) == Some(at))
            .min_by(|a, b| far(&a.bounds).partial_cmp(&far(&b.bounds)).unwrap_or(std::cmp::Ordering::Equal))
            .map(|h| Pos::new(h.block, h.offset_near(p)))
            .or_else(|| self.cell_lines(at).last().map(|l| Pos::new(l.0, l.2)))
    }

    /// A press on a line of text, or in a cell: the caret, or with ⇧ the selection's end, comes
    /// here; the second click takes the word and the third the paragraph.
    pub(super) fn press_text(&mut self, pos: Pos, ev: &MouseDownEvent, cx: &mut Context<Self>) {
        self.core.break_coalescing();
        self.core.block_sel = None;
        self.goal_x = None;
        self.dragging = ev.click_count == 1;
        self.pressed = true;
        if ev.modifiers.shift && ev.click_count == 1 {
            if !self.cell_drag_to(ev.position, cx) { self.core.sel.head = pos; self.caret_from(ev.position); }
            return cx.notify();
        }
        self.core.cell_sel = None;
        self.core.sel = Selection::caret(pos);
        self.caret_from(ev.position);
        let text = self.core.text_of(pos.block).map(|t| t.text.clone()).unwrap_or_default();
        let range = match ev.click_count {
            0 | 1 => pos.offset..pos.offset,
            2 => {
                let at = self.line_hits.borrow().iter().find(|h| h.block == pos.block && h.bounds.contains(&ev.position)).map_or(pos.offset, |h| h.under(ev.position));
                word_at(&text, if at >= text.len() { prev_grapheme(&text, at) } else { at })
            }
            _ => 0..text.len(),
        };
        self.core.sel = Selection { anchor: Pos::new(pos.block, range.start), head: Pos::new(pos.block, range.end) };
        cx.notify();
    }

    /// A text drag that began in a cell: it selects the text there, and cells once it comes to
    /// another one. False if it began elsewhere.
    pub(super) fn cell_drag_to(&mut self, p: Point<Pixels>, cx: &mut Context<Self>) -> bool {
        let Some((table, row, col)) = self.core.cell_of(self.core.sel.anchor.block) else { return false };
        let cell = self.cell_hits.borrow().iter().find(|h| h.table == table && h.bounds.contains(&p)).cloned();
        let Some(cell) = cell else { return true };
        if (cell.row, cell.col) != (row, col) { self.select_cells_to((table, row, col), (cell.row, cell.col)); }
        else if let Some(pos) = self.cell_pos(&cell, p) {
            self.core.cell_sel = None;
            self.core.sel.head = pos;
            self.caret_from(p);
        }
        cx.notify();
        true
    }

    fn select_cells_to(&mut self, (table, row, col): At, head: (usize, usize)) {
        self.core.sel = Selection::caret(self.core.sel.anchor);
        self.core.block_sel = None;
        self.core.cell_sel = Some(CellSel { table, anchor: (row, col), head, kind: CellSelKind::Range });
    }

    // ----------------------------------------------------------------- keys

    /// The lines of a cell from the top, those of the tables in it among them.
    pub(super) fn cell_lines(&self, (table, row, col): At) -> Vec<TextLine> {
        let mut out = vec![];
        if let Some(cell) = self.core.table(table).and_then(|t| t.rows.get(row)?.get(col)) { self.lines_in(cell, &mut out); }
        out
    }

    pub(super) fn table_lines(&self, t: &Table, out: &mut Vec<TextLine>) {
        for (_, _, cell) in t.cells() { self.lines_in(cell, out); }
    }

    fn lines_in(&self, cell: &TableCell, out: &mut Vec<TextLine>) {
        for p in layout::cell_paras(cell) {
            match &p.block.kind {
                BlockKind::Table(t) => self.table_lines(t, out),
                k if layout::is_box(k) => {}
                _ => match self.pages.inlines.get(&p.block.id) {
                    Some(lines) => out.extend(lines.iter().map(|l| (p.block.id, l.start, l.end))),
                    None => out.push((p.block.id, 0, p.block.text.len())),
                },
            }
        }
    }

    pub(super) fn arrow(&mut self, key: Arrow, extend: bool, window: &mut Window, cx: &mut Context<Self>) {
        use Arrow::*;
        if extend && self.extend_cells(key, cx) { return }
        match (key, self.caret_goes_down()) {
            (Left, false) | (Up, true) => self.step(false, extend, cx),
            (Right, false) | (Down, true) => self.step(true, extend, cx),
            (Up, false) => self.step_line(false, extend, window, cx),
            (Down, false) => self.step_line(true, extend, window, cx),
            (Left, true) => self.step_column(true, extend, cx),
            (Right, true) => self.step_column(false, extend, cx),
        }
    }

    /// The caret is in a cell with 竖排文字.
    fn caret_goes_down(&self) -> bool {
        self.core.cell_of(self.core.sel.head.block).and_then(|(t, r, c)| self.core.table(t)?.rows.get(r)?.get(c).map(layout::goes_down)).unwrap_or(false)
    }

    /// ⇧ and an arrow while cells are selected: one more of them, or one less.
    fn extend_cells(&mut self, key: Arrow, cx: &mut Context<Self>) -> bool {
        let Some(s) = self.core.cell_sel.filter(|s| s.kind == CellSelKind::Range) else { return false };
        let Some(r) = self.core.table(s.table).map(|t| (t.rows.len(), t.ncols())) else { return false };
        let (row, col) = s.head;
        let head = match key {
            Arrow::Left => (row, col.saturating_sub(1)),
            Arrow::Right => (row, (col + 1).min(r.1 - 1)),
            Arrow::Up => (row.saturating_sub(1), col),
            Arrow::Down => ((row + 1).min(r.0 - 1), col),
        };
        self.core.cell_sel = (head != s.anchor).then_some(CellSel { head, ..s });
        cx.notify();
        true
    }

    /// The caret, or the selection's end, moves to `pos`. A selection that began in a cell goes
    /// on by cells in the others of its table, and not out of it.
    pub(super) fn go(&mut self, pos: Pos, extend: bool, cx: &mut Context<Self>) {
        let from = self.core.cell_of(self.core.sel.anchor.block).filter(|_| extend);
        match (from, self.core.cell_of(pos.block)) {
            (Some(a), Some(b)) if a.0 == b.0 && a != b => { self.select_cells_to(a, (b.1, b.2)); cx.notify() }
            (Some(a), b) if b != Some(a) => {}
            _ => self.move_to(pos, extend, cx),
        }
    }

    /// The line ↑ or ↓ comes to from line `i`, at `x` in the window: the next one in the cell, or
    /// one in the cell above or below, and past the table what is beside it.
    pub(super) fn line_beyond(&self, flat: &[TextLine], mut i: usize, down: bool, x: Pixels) -> Option<TextLine> {
        let mut around = self.core.cell_of(flat.get(i)?.0);
        loop {
            let next = if down { i.checked_add(1) } else { i.checked_sub(1) }.and_then(|i| flat.get(i)).copied();
            match next.and_then(|l| Some((l, self.table_in(l.0, around)?))) {
                Some((l, None)) => return Some(l),
                Some((_, Some(table))) => return self.line_into(table, None, down, x),
                None => {}
            }
            let (table, row, col) = around?;
            let t = self.core.table(table)?;
            let beside = if down { Some(row + t.rows[row][col].rowspan.max(1) as usize).filter(|r| *r < t.rows.len()) } else { row.checked_sub(1) };
            if let Some(l) = beside.and_then(|r| self.line_into(table, Some((r, col)), down, x)) { return Some(l) }
            let mut lines = vec![];
            self.table_lines(t, &mut lines);
            let end = if down { lines.last() } else { lines.first() }?;
            i = flat.iter().position(|l| l == end)?;
            around = self.core.cell_of(table);
        }
    }

    /// The outermost table that a block is in within a cell, or on the page (`around` none); none
    /// at all if the block is not there.
    fn table_in(&self, block: BlockId, around: Option<At>) -> Option<Option<BlockId>> {
        let (mut table, mut cell) = (None, self.core.cell_of(block));
        while cell != around {
            table = Some(cell?.0);
            cell = self.core.cell_of(cell?.0);
        }
        Some(table)
    }

    /// The first line below, or the last above, from a slot of a table on, in the column at `x`.
    fn line_into(&self, table: BlockId, slot: Option<(usize, usize)>, down: bool, x: Pixels) -> Option<TextLine> {
        let t = self.core.table(table)?;
        let (row, col) = slot.unwrap_or((if down { 0 } else { t.rows.len().checked_sub(1)? }, 0));
        let rows: Vec<usize> = if down { (row..t.rows.len()).collect() } else { (0..=row).rev().collect() };
        rows.into_iter().find_map(|r| {
            let tall = |h: &render::CellHit| t.rows.get(h.row).and_then(|c| c.get(h.col)).map_or(1, |c| c.rowspan.max(1) as usize);
            let hit = self.cell_hits.borrow().iter().find(|h| h.table == table && (h.row..h.row + tall(h)).contains(&r) && x >= h.bounds.left() && x < h.bounds.right()).map(|h| (h.row, h.col));
            let (r, c) = hit.unwrap_or_else(|| t.origin(r, col.min(t.ncols().saturating_sub(1))));
            let lines = self.cell_lines((table, r, c));
            let line = *if down { lines.first() } else { lines.last() }?;
            match self.table_in(line.0, Some((table, r, c)))? {
                Some(inner) => self.line_into(inner, None, down, x),
                None => Some(line),
            }
        })
    }

    /// ← and → in 竖排文字: the column beside, then the cell beside.
    fn step_column(&mut self, next: bool, extend: bool, cx: &mut Context<Self>) {
        let head = self.core.sel.head;
        let Some(at) = self.core.cell_of(head.block) else { return };
        let to = {
            let hits = self.line_hits.borrow();
            hits.iter().find(|h| h.down && self.caret_on((h.block, h.start, h.end))).and_then(|cur| {
                let (x, y) = (cur.bounds.left(), cur.caret(head.offset).top());
                hits.iter().filter(|h| h.down && if next { h.bounds.left() < x } else { h.bounds.left() > x } && self.core.cell_of(h.block) == Some(at))
                    .min_by(|a, b| (a.bounds.left() - x).abs().partial_cmp(&(b.bounds.left() - x).abs()).unwrap_or(std::cmp::Ordering::Equal))
                    .map(|h| { let at = h.offset_near(point(h.bounds.left(), y)); (Pos::new(h.block, at), at == h.end) })
            })
        };
        let to = to.or_else(|| {
            let t = self.core.table(at.0)?;
            let col = if next { at.2.checked_sub(1)? } else { Some(at.2 + t.rows[at.1][at.2].colspan.max(1) as usize).filter(|c| *c < t.ncols())? };
            let (r, c) = t.origin(at.1, col);
            let lines = self.cell_lines((at.0, r, c));
            Some((if next { lines.last().map(|l| Pos::new(l.0, l.2)) } else { lines.first().map(|l| Pos::new(l.0, l.1)) }?, false))
        });
        self.goal_x = None;
        let Some((pos, end)) = to else { return self.step(next, extend, cx) };
        self.go(pos, extend, cx);
        self.line_end = end.then_some(pos);
    }

    /// Home and End in 竖排文字: the ends of the column.
    pub(super) fn column_edge(&self, end: bool) -> Option<Pos> {
        self.line_hits.borrow().iter().find(|h| h.down && self.caret_on((h.block, h.start, h.end))).map(|h| Pos::new(h.block, if end { h.end } else { h.start }))
    }

    // ------------------------------------------------------------- commands

    /// The text of the selected cells, which a command changes as a whole.
    pub(super) fn whole_cells(&self) -> Option<Vec<BlockId>> {
        self.core.cell_sel.map(|_| self.core.cell_text_blocks().into_iter().filter(|id| !self.core.is_code(*id)).collect())
    }

    /// Typed or pasted text goes to the caret, in the first of the selected cells.
    pub(super) fn leave_cells(&mut self) { (self.core.cell_sel, self.core.block_sel) = (None, None); }

    /// ⌫ and ⌦ with cells selected. False if there are none.
    pub(super) fn clear_cells(&mut self, cx: &mut Context<Self>) -> bool {
        if self.core.cell_sel.is_none() { return false }
        self.core.table_clear_cells();
        self.core.dirty = false;
        self.changed(cx);
        true
    }

    /// ⌘B and the like: off again if all of the selection has it.
    pub(super) fn toggle_mark(&mut self, get: fn(&Marks) -> bool, set: fn(&mut Marks, bool), cx: &mut Context<Self>) {
        if let Some(ids) = self.whole_cells() {
            let all = ids.iter().all(|id| self.core.text_of(*id).is_none_or(|t| t.all_marks(0..t.len(), get)));
            self.core.apply_marks_to_blocks(&ids, |m| set(m, !all));
        } else {
            self.core.toggle_mark(get, set);
            if self.core.sel.is_collapsed() { return cx.notify() }
        }
        self.core.dirty = false;
        self.changed(cx);
    }

    /// Does `f` to the runs of the selected cells or of the selection.
    pub(super) fn mark_selection(&mut self, f: impl Fn(&mut Marks)) {
        match self.whole_cells() { Some(ids) => self.core.apply_marks_to_blocks(&ids, f), None => self.core.apply_marks(f) }
    }

    /// Nothing is selected, neither text nor cells.
    pub(super) fn bare_caret(&self) -> bool { self.core.sel.is_collapsed() && self.core.cell_sel.is_none() }

    /// The text ⌘A takes first: all there is in the caret's cell.
    pub(super) fn cell_text(&self) -> Option<Selection> {
        let lines = self.cell_lines(self.core.cell_of(self.core.sel.head.block)?);
        Some(Selection { anchor: Pos::new(lines.first()?.0, 0), head: Pos::new(lines.last()?.0, lines.last()?.2) })
    }

    /// No cell is selected: the commands on cells take the caret's, or if it is not in the bar's
    /// table the one last pointed at.
    pub(super) fn table_seed_sel(&mut self) {
        if self.core.cell_sel.is_some() { return }
        let lone = |table, at| CellSel { table, anchor: at, head: at, kind: CellSelKind::Range };
        match (self.core.cell_of(self.core.sel.head.block), self.hover_table) {
            (Some((table, r, c)), hover) if hover.is_none_or(|h| h == table) => self.core.cell_sel = Some(lone(table, (r, c))),
            (_, Some(table)) => self.core.select_cells(lone(table, self.hover_cell.unwrap_or((0, 0)))),
            _ => {}
        }
    }

    /// Only the caret's cell was selected, for a command that is done.
    pub(super) fn drop_lone_cell(&mut self) {
        let here = self.core.cell_of(self.core.sel.head.block);
        if self.core.cell_sel.is_some_and(|s| s.kind == CellSelKind::Range && s.anchor == s.head && here == Some((s.table, s.anchor.0, s.anchor.1))) { self.core.cell_sel = None; }
    }

    /// A row or column command at the caret, or on all rows and columns of the selected cells.
    pub(super) fn table_lines_op(&mut self, op: TableOp, (table, r, c): At) {
        let many = self.core.cell_sel.filter(|s| s.table == table && s.anchor != s.head).and_then(|_| self.core.cell_range()).map(|(_, r)| r);
        let (top, bottom, left, right) = many.map_or((r, r, c, c), |r| (r.top, r.bottom, r.left, r.right));
        match op {
            TableOp::InsertRowBelow => self.core.table_insert(table, false, bottom + 1),
            TableOp::InsertRowAbove => self.core.table_insert(table, false, top),
            TableOp::InsertColRight => self.core.table_insert(table, true, right + 1),
            TableOp::InsertColLeft => self.core.table_insert(table, true, left),
            TableOp::DeleteRow if many.is_none() => self.core.table_delete_row(table, r),
            _ => {
                let (anchor, head, kind) = if matches!(op, TableOp::DeleteRow) { ((top, 0), (bottom, 0), CellSelKind::Rows) } else { ((0, left), (0, right), CellSelKind::Cols) };
                self.core.cell_sel = Some(CellSel { table, anchor, head, kind });
                self.core.table_delete_selected();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Block, Document, Inline, InlineKind, NoteBody, RichText, Tracked};
    // `gpui::*` brings GPUI's own `test` macro: `#[test]` must stay the built-in one.
    use std::prelude::v1::test;

    fn draw(cx: &mut VisualTestContext) { cx.run_until_parked(); cx.update(|window, app| window.draw(app).clear()) }

    fn cells(rows: &[&[&str]]) -> Block { pureoffice_core::legacy::table_block(rows.iter().map(|r| r.iter().map(|t| t.to_string()).collect()).collect()) }

    fn open(blocks: Vec<Block>, cx: &mut TestAppContext) -> (Entity<WriterView>, &mut VisualTestContext) {
        cx.update(super::super::bind_keys);
        let doc = Document { blocks, ..Default::default() };
        let (view, cx) = cx.add_window_view(|window, cx| WriterView::build(doc, None, Default::default(), window, cx));
        cx.simulate_resize(size(px(1200.), px(900.)));
        cx.update(|window, app| { let focus = view.read(app).focus.clone(); window.focus(&focus) });
        draw(cx);
        draw(cx);
        (view, cx)
    }

    fn texts_of(v: &WriterView) -> impl Iterator<Item = BlockId> { v.core.units().into_iter().filter(|u| u.text).map(|u| u.id) }

    /// The paragraph with this text, and where in it: `"te|xt"`.
    fn find(v: &WriterView, at: &str) -> Pos {
        let text = at.replace('|', "");
        let id = texts_of(v).find(|id| v.core.text_of(*id).unwrap().text == text).unwrap_or_else(|| panic!("no {text}"));
        Pos::new(id, at.find('|').unwrap_or(0))
    }

    /// Where in the window that is.
    fn spot(v: &WriterView, at: &str) -> Point<Pixels> {
        let pos = find(v, at);
        let hits = v.line_hits.borrow();
        let b = hits.iter().find(|h| h.block == pos.block && (h.start..=h.end).contains(&pos.offset)).unwrap_or_else(|| panic!("{at} is not painted")).caret(pos.offset);
        if b.size.width == px(0.) { point(b.left(), b.center().y) } else { point(b.center().x, b.top()) }
    }

    fn shown(v: &WriterView) -> String {
        let show = |p: Pos| { let mut t = v.core.text_of(p.block).unwrap().text.clone(); t.insert(p.offset, '|'); t };
        if let Some(s) = v.core.cell_sel { return format!("{:?}-{:?}", s.anchor, s.head) }
        let (a, h) = (v.core.sel.anchor, v.core.sel.head);
        if a == h { show(h) } else if a.block == h.block { let t = v.core.text_of(a.block).unwrap(); format!("[{}]", &t.text[a.offset.min(h.offset)..a.offset.max(h.offset)]) } else { format!("{}…{}", show(a), show(h)) }
    }

    macro_rules! at { ($view:expr, $cx:expr, $at:expr) => { $view.read_with($cx, |v, _| spot(v, $at)) } }
    macro_rules! shows { ($view:expr, $cx:expr, $what:expr) => { assert_eq!($view.read_with($cx, |v, _| shown(v)), $what) } }

    fn press(p: Point<Pixels>, clicks: usize, modifiers: Modifiers, cx: &mut VisualTestContext) {
        cx.simulate_event(MouseDownEvent { position: p, modifiers, button: MouseButton::Left, click_count: clicks, first_mouse: false });
        cx.simulate_event(MouseUpEvent { position: p, modifiers, button: MouseButton::Left, click_count: clicks });
        draw(cx);
    }

    fn drag(from: Point<Pixels>, over: &[Point<Pixels>], cx: &mut VisualTestContext) {
        cx.simulate_mouse_down(from, MouseButton::Left, Modifiers::default());
        for p in over { cx.simulate_mouse_move(*p, MouseButton::Left, Modifiers::default()); draw(cx); }
        cx.simulate_mouse_up(*over.last().unwrap(), MouseButton::Left, Modifiers::default());
        draw(cx);
    }

    #[gpui::test]
    fn a_click_or_a_drag_goes_where_the_text_is(cx: &mut TestAppContext) {
        let (view, cx) = open(vec![Block::text("above it all"), Block::text("under the bar"), Block::text(""), cells(&[&["first words\nsecond line of it\nthird", "beside"], &["below", ""]]), Block::text("under")], cx);
        let none = Modifiers::default();
        for text in ["fi|rst words", "second li|ne of it", "|third", "besi|de", "above| it all"] {
            let p = at!(view, cx, text);
            press(p, 1, none, cx);
            shows!(view, cx, text);
        }
        // Past a line's end, and under the last one, of a cell that is not full.
        let (p, q) = (at!(view, cx, "third|"), at!(view, cx, "beside|"));
        press(p + point(px(40.), px(0.)), 1, none, cx);
        shows!(view, cx, "third|");
        press(point(q.x + px(9.), p.y), 1, none, cx);
        shows!(view, cx, "beside|");
        // Typing goes there.
        let p = at!(view, cx, "second| line of it");
        press(p, 1, none, cx);
        cx.simulate_input("ly");
        draw(cx);
        shows!(view, cx, "secondly| line of it");

        // Words, paragraphs, and on from the caret with shift; in a cell as on the page.
        let p = at!(view, cx, "secondly li|ne of it");
        press(p, 2, none, cx);
        shows!(view, cx, "[line]");
        press(p, 3, none, cx);
        shows!(view, cx, "[secondly line of it]");
        let (p, q) = (at!(view, cx, "above i|t all"), at!(view, cx, "above it all|"));
        press(p, 2, none, cx);
        shows!(view, cx, "[it]");
        press(q - point(px(1.), px(0.)), 2, none, cx);
        shows!(view, cx, "[all]");
        press(p, 1, none, cx);
        press(q, 1, Modifiers::shift(), cx);
        shows!(view, cx, "[t all]");
        let (p, q, r) = (at!(view, cx, "first| words"), at!(view, cx, "thi|rd"), at!(view, cx, "bel|ow"));
        press(p, 1, none, cx);
        press(q, 1, Modifiers::shift(), cx);
        shows!(view, cx, "first| words…thi|rd");
        press(r, 1, Modifiers::shift(), cx);
        shows!(view, cx, "(0, 0)-(1, 0)");

        // A drag selects text in the cell, cells beyond it, and text again back in it.
        drag(p, &[q], cx);
        shows!(view, cx, "first| words…thi|rd");
        let beside = at!(view, cx, "bes|ide");
        drag(p, &[q, beside, r], cx);
        shows!(view, cx, "(0, 0)-(1, 0)");
        drag(p, &[beside, q], cx);
        shows!(view, cx, "first| words…thi|rd");
        // Out of the table it stays as it was.
        let under = at!(view, cx, "un|der");
        drag(p, &[beside, under], cx);
        shows!(view, cx, "(0, 0)-(0, 1)");
        press(p, 1, none, cx);
        shows!(view, cx, "first| words");
    }

    #[gpui::test]
    fn arrows_go_through_the_cells(cx: &mut TestAppContext) {
        let mut table = cells(&[&["a1\na2", "b1"], &["c1", "d1"], &["e1", "f1"]]);
        if let BlockKind::Table(t) = &mut table.kind {
            t.rows[1][1].blocks = vec![Block::text("in"), cells(&[&["n1", "n2"], &["n3", "n4"]]), Block::text("out")];
        }
        let (view, cx) = open(vec![Block::text("top"), table, Block::text("end")], cx);
        let walk = |from: &str, keys: &str, cx: &mut VisualTestContext| {
            view.update(cx, |v, cx| { v.core.sel = Selection::caret(find(v, from)); v.core.cell_sel = None; v.goal_x = None; cx.notify() });
            draw(cx);
            let mut out = vec![];
            for key in keys.split(' ') { cx.simulate_keystrokes(key); draw(cx); out.push(view.read_with(cx, |v, _| shown(v))); }
            out.join(" ")
        };
        let walks = [
            ("to|p", "down down down down down down", "a|1 a|2 c|1 e|1 en|d en|d"),
            ("en|d", "up up up up up", "e|1 c|1 a|2 a|1 to|p"),
            ("b|1", "down down down down down down", "i|n |n1 |n3 o|ut f|1 end|"),
            ("f|1", "up up up up up", "o|ut |n3 |n1 i|n b|1"),
            ("n|2", "up", "in|"),
            ("a2|", "right right right right right", "|b1 b|1 b1| |c1 c|1"),
            ("|top", "left right right right right", "|top t|op to|p top| |a1"),
            ("|end", "left left left left", "f1| f|1 |f1 e1|"),
            // Selecting: text in the cell, then cells, and over the table from outside.
            ("a|1", "shift-right shift-right shift-right shift-right", "[1] a|1…|a2 a|1…a|2 a|1…a2|"),
            ("a2|", "shift-right shift-down shift-left shift-up shift-right", "(0, 0)-(0, 1) (0, 0)-(1, 1) (0, 0)-(1, 0) a2| (0, 0)-(0, 1)"),
            ("a|1", "shift-down shift-down shift-down shift-down left", "a|1…a|2 (0, 0)-(1, 0) (0, 0)-(2, 0) (0, 0)-(2, 0) |a1"),
            ("f1|", "shift-right shift-down", "f1| f1|"),
            ("top|", "shift-right shift-left", "top|…|end top|"),

            // Tab: from cell to cell, a new row after the last one.
            ("a|1", "tab tab shift-tab shift-tab shift-tab", "b1| c1| b1| a2| a2|"),
        ];
        let wrong: Vec<_> = walks.into_iter().filter_map(|(from, keys, want)| Some((from, keys, walk(from, keys, cx))).filter(|w| w.2 != want)).collect();
        assert!(wrong.is_empty(), "{wrong:#?}");
        assert_eq!(walk("f|1", "tab", cx), "|");
        view.read_with(cx, |v, _| assert_eq!(v.core.cell_of(v.core.sel.head.block).map(|c| (c.1, c.2)), Some((3, 0))));
        cx.simulate_keystrokes("cmd-z");
        view.read_with(cx, |v, _| { let BlockKind::Table(t) = &v.core.doc.blocks[1].kind else { unreachable!() }; assert_eq!(t.rows.len(), 3) });
        // Tracked, the row is an insertion.
        view.update(cx, |v, _| v.core.doc.tracking.enabled = true);
        walk("f|1", "tab", cx);
        view.read_with(cx, |v, _| { let BlockKind::Table(t) = &v.core.doc.blocks[1].kind else { unreachable!() }; assert!(t.rows.len() == 4 && t.row_revisions[3].as_ref().is_some_and(|r: &Tracked| r.author == v.core.doc.tracking.author || !r.id.is_empty())) });
    }

    /// The end of a line that wraps is the start of the next one: the caret shows at one of them.
    #[gpui::test]
    fn the_caret_is_on_one_line(cx: &mut TestAppContext) {
        let long = "一二三四五六七八九十".repeat(30);
        let mut table = cells(&[&[&long, &long, "beside"], &["below", "", ""]]);
        if let BlockKind::Table(t) = &mut table.kind { t.rows[0][1].vertical = true; }
        let (view, cx) = open(vec![Block::text(&long), Block::text("between"), table], cx);
        let (body, cell, down) = view.read_with(cx, |v, _| { let BlockKind::Table(t) = &v.core.doc.blocks[2].kind else { unreachable!() }; (v.core.doc.blocks[0].id, t.rows[0][0].blocks[0].id, t.rows[0][1].blocks[0].id) });
        view.update(cx, |v, cx| v.set_zoom(1., cx));
        draw(cx);
        for id in [body, cell, down] {
            let painted = |cx: &mut VisualTestContext| view.read_with(cx, |v, _| v.line_hits.borrow().iter().filter(|h| h.block == id).cloned().collect::<Vec<_>>());
            let lines = painted(cx);
            assert!(lines.len() > 2 && lines[0].end == lines[1].start, "{:?}", lines.iter().map(|h| (h.down, h.start, h.end, h.bounds)).collect::<Vec<_>>());
            let on = |cx: &mut VisualTestContext| { draw(cx); view.read_with(cx, |v, _| (v.core.sel.head.offset, lines.iter().map(|h| v.caret_in(id, &layout::Line { start: h.start, end: h.end, h: 0. }).is_some()).collect::<Vec<_>>())) };
            let only = |i: usize| (0..lines.len()).map(|k| k == i).collect::<Vec<_>>();
            let (next, back) = if id == down { ("left", "right") } else { ("down", "up") };
            // From the first character down through every line and back.
            view.update(cx, |v, _| (v.core.sel, v.goal_x) = (Selection::caret(Pos::new(id, 0)), None));
            assert_eq!(on(cx), (0, only(0)));
            for (i, line) in lines.iter().enumerate().skip(1) { cx.simulate_keystrokes(next); assert_eq!(on(cx), (line.start, only(i))); }
            for (i, line) in lines.iter().enumerate().rev().skip(1) { cx.simulate_keystrokes(back); assert_eq!(on(cx), (line.start, only(i))); }
            // End stays on its line, and → goes on from there.
            cx.simulate_keystrokes("end");
            assert_eq!(on(cx), (lines[0].end, only(0)));
            cx.simulate_keystrokes("end");
            assert_eq!(on(cx), (lines[0].end, only(0)));
            cx.simulate_keystrokes(next);
            assert_eq!(on(cx), (lines[1].end, only(1)));
            cx.simulate_keystrokes("home");
            assert_eq!(on(cx), (lines[1].start, only(1)));
            // A click at a line's end, or at the start of the next.
            let edge = |h: &render::LineHit, end: bool| {
                // A quarter into the last character, or into the first one.
                let (a, b) = if end { (h.end, h.end - 3) } else { (h.start, h.start + 3) };
                let (a, b) = (h.caret(a).origin, h.caret(b).origin);
                let p = a + (b - a) * 0.25;
                if h.down { point(h.bounds.center().x, p.y) } else { point(p.x, h.bounds.center().y) }
            };
            // The page went with the caret.
            let lines = painted(cx);
            press(edge(&lines[1], true), 1, Modifiers::default(), cx);
            assert_eq!(on(cx), (lines[1].end, only(1)));
            press(edge(&lines[2], false), 1, Modifiers::default(), cx);
            assert_eq!(on(cx), (lines[2].start, only(2)));
        }
    }

    #[gpui::test]
    fn commands_take_all_of_the_selected_cells(cx: &mut TestAppContext) {
        let (view, cx) = open(vec![cells(&[&["a", "b\nbb", "c"], &["d", "e", "f"], &["g", "h", "i"]])], cx);
        let texts = |cx: &mut VisualTestContext| view.read_with(cx, |v, _| {
            let Some(BlockKind::Table(t)) = v.core.doc.blocks.iter().map(|b| &b.kind).find(|k| matches!(k, BlockKind::Table(_))) else { return vec![] };
            t.rows.iter().map(|r| r.iter().map(|c| c.blocks.iter().map(|b| b.text.text.as_str()).collect::<Vec<_>>().join("/")).collect::<Vec<_>>().join(" ")).collect::<Vec<_>>()
        });
        let bold = |cx: &mut VisualTestContext| view.read_with(cx, |v, _| {
            texts_of(v).filter_map(|id| v.core.text_of(id)).filter(|t| !t.is_empty() && t.all_marks(0..t.len(), |m| m.bold)).map(|t| t.text.clone()).collect::<Vec<_>>().join(" ")
        });
        let (a, e) = (at!(view, cx, "a|"), at!(view, cx, "e|"));
        drag(a, &[e], cx);
        shows!(view, cx, "(0, 0)-(1, 1)");
        cx.simulate_keystrokes("cmd-b");
        assert_eq!(bold(cx), "a b bb d e");
        cx.simulate_keystrokes("cmd-b");
        assert_eq!(bold(cx), "");
        view.update(cx, |v, cx| { v.set_font_size(20., cx); v.change_case(pureoffice_core::editor::case::CaseChange::Upper, cx); });
        assert_eq!(texts(cx), ["A B/BB c", "D E f", "g h i"]);
        view.read_with(cx, |v, _| assert!(v.core.text_of(find(v, "BB").block).unwrap().all_marks(0..2, |m| m.size == Some(20.))));
        cx.simulate_keystrokes("cmd-c");
        cx.update(|_, app| { let t = app.read_from_clipboard().unwrap().text().unwrap(); assert!(["A", "BB", "D", "E"].iter().all(|s| t.contains(s)) && !t.contains(['c', 'f', 'g']), "{t}") });
        cx.simulate_keystrokes("backspace");
        assert_eq!(texts(cx), ["  c", "  f", "g h i"]);
        cx.simulate_keystrokes("cmd-z");
        assert_eq!(texts(cx), ["A B/BB c", "D E f", "g h i"]);

        // 格式刷 on cells, and only for what is selected after it.
        press(at!(view, cx, "g|"), 2, Modifiers::default(), cx);
        cx.simulate_keystrokes("cmd-b");
        view.update(cx, |v, cx| v.copy_format(false, cx));
        cx.simulate_event(MouseUpEvent { position: a, modifiers: Modifiers::default(), button: MouseButton::Left, click_count: 1 });
        assert!(view.read_with(cx, |v, _| v.brush_active()));
        drag(e, &[at!(view, cx, "f|")], cx);
        assert_eq!(bold(cx), "E f g");
        assert!(!view.read_with(cx, |v, _| v.brush_active()));

        // Rows and columns of all of them; a caret's own.
        let row = |cx: &mut VisualTestContext, op| { view.update(cx, |v, cx| v.table_op(op, cx)); draw(cx); let t = texts(cx); cx.simulate_keystrokes("cmd-z"); draw(cx); t };
        drag(a, &[e], cx);
        assert_eq!(row(cx, TableOp::DeleteRow), ["g h i"]);
        drag(a, &[e], cx);
        assert_eq!(row(cx, TableOp::DeleteCol), ["c", "f", "i"]);
        drag(a, &[e], cx);
        assert_eq!(row(cx, TableOp::InsertRowBelow), ["A B/BB c", "D E f", "  ", "g h i"]);
        press(e, 1, Modifiers::default(), cx);
        assert_eq!(row(cx, TableOp::DeleteRow), ["A B/BB c", "g h i"]);
        press(e, 1, Modifiers::default(), cx);
        assert_eq!(row(cx, TableOp::InsertColLeft), ["A  B/BB c", "D  E f", "g  h i"]);

        // Merged and split, with only the caret there.
        drag(a, &[e], cx);
        view.update(cx, |v, cx| v.table_op(TableOp::Merge, cx));
        draw(cx);
        press(a, 1, Modifiers::default(), cx);
        view.update(cx, |v, cx| v.table_op(TableOp::Split, cx));
        draw(cx);
        shows!(view, cx, "(0, 0)-(1, 1)");
        let BlockKind::Table(t) = view.read_with(cx, |v, _| v.core.doc.blocks[0].kind.clone()) else { unreachable!() };
        assert!(t.rows.iter().flatten().all(|c| c.rowspan == 1 && c.colspan == 1));
        // The cell with the caret, though the mouse went over another.
        press(a, 1, Modifiers::default(), cx);
        let caret = view.read_with(cx, |v, _| v.core.sel);
        let i = at!(view, cx, "i|");
        cx.simulate_mouse_move(i, None, Modifiers::default());
        view.update(cx, |v, cx| { v.table_valign_op(Some("middle"), cx); assert!(v.core.cell_sel.is_none() && v.core.sel == caret); });
        let BlockKind::Table(t) = view.read_with(cx, |v, _| v.core.doc.blocks[0].kind.clone()) else { unreachable!() };
        assert_eq!(t.rows.iter().flatten().map(|c| c.valign.is_some()).collect::<Vec<_>>(), [true, false, false, false, false, false, false, false, false]);

        // ⌘A: the cell's text, the table, the document. The first is replaced by what is typed.
        press(i, 1, Modifiers::default(), cx);
        cx.simulate_keystrokes("cmd-a");
        shows!(view, cx, "[i]");
        cx.simulate_keystrokes("cmd-a");
        shows!(view, cx, "(0, 0)-(2, 2)");
        cx.simulate_keystrokes("escape");
        cx.simulate_keystrokes("cmd-a");
        cx.simulate_input("new");
        assert!(texts(cx)[2].ends_with(" new"), "{:?}", texts(cx));
        // The menu goes with the table.
        cx.simulate_mouse_down(i, MouseButton::Right, Modifiers::default());
        cx.simulate_mouse_up(i, MouseButton::Right, Modifiers::default());
        view.update(cx, |v, cx| { assert!(v.table_menu.is_some()); v.table_op(TableOp::DeleteTable, cx); assert!(v.table_menu.is_none()); });
        assert!(texts(cx).is_empty());
    }

    #[gpui::test]
    fn text_down_a_cell_has_its_caret(cx: &mut TestAppContext) {
        let mut table = cells(&[&["left", "竖排的文字\n第二", "right"]]);
        if let BlockKind::Table(t) = &mut table.kind {
            let cell = &mut t.rows[0][1];
            cell.vertical = true;
            let note = Marks { inline: Some(Inline { kind: InlineKind::Note(NoteBody { end: false, body: RichText::plain("注") }), xml: String::new() }), ..Default::default() };
            let mut text = RichText::plain("甲");
            text.push("\u{fffc}", note);
            text.push("乙", Marks::default());
            cell.blocks.push(Block::new(BlockKind::Ordered { seq: None }, text));
        }
        let (view, cx) = open(vec![table], cx);
        // The first column is the right one; a character is below the one before it.
        let [a, b, c, d] = ["|竖排的文字", "竖排|的文字", "|第二", "甲\u{fffc}|乙"].map(|t| at!(view, cx, t));
        assert!(a.x == b.x && a.y < b.y && c.x < a.x && c.y == a.y && d.x < c.x && d.y > c.y);
        for text in ["|竖排的文字", "竖排|的文字", "竖排的文字|", "第|二", "|甲\u{fffc}乙", "甲|\u{fffc}乙", "甲\u{fffc}|乙", "甲\u{fffc}乙|"] {
            let p = at!(view, cx, text);
            press(p, 1, Modifiers::default(), cx);
            shows!(view, cx, text);
        }
        let keys = |keys: &str, cx: &mut VisualTestContext| keys.split(' ').map(|k| { cx.simulate_keystrokes(k); draw(cx); view.read_with(cx, |v, _| shown(v)) }).collect::<Vec<_>>().join(" ");
        press(b, 1, Modifiers::default(), cx);
        assert_eq!(keys("down up up left right home end", cx), "竖排的|文字 竖排|的文字 竖|排的文字 第|二 竖|排的文字 |竖排的文字 竖排的文字|");
        assert_eq!(keys("shift-up shift-up right", cx), "[字] [文字] |right");
        press(a, 1, Modifiers::default(), cx);
        assert_eq!(keys("right left", cx), "|right 甲\u{fffc}乙|");
        let end = at!(view, cx, "竖排的文|字");
        drag(a, &[b, end], cx);
        shows!(view, cx, "[竖排的文]");
        cx.simulate_input("横");
        draw(cx);
        shows!(view, cx, "横|字");
        press(a, 2, Modifiers::default(), cx);
        shows!(view, cx, "[横]");
    }
}
