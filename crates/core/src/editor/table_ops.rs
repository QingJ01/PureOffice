//! 表格 operations on the document: cell / row / column selection and the
//! edits behind the table toolbar and the block menu.

use super::core::{Core, EditKind, Pos, Seg, Selection, TITLE, block_at, block_at_mut};
use super::erase::Area;
use crate::model::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CellSelKind {
    /// A rectangle dragged across cells.
    Range,
    /// Whole rows (row bar).
    Rows,
    /// Whole columns (column bar).
    Cols,
}

/// Selected cells of one table, from `anchor` to `head` (grid slots).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CellSel {
    pub table: BlockId,
    pub anchor: (usize, usize),
    pub head: (usize, usize),
    pub kind: CellSelKind,
}

impl CellSel {
    /// The selected slots before merged cells widen them.
    pub fn raw(&self, t: &Table) -> CellRange {
        let (nr, nc) = (t.rows.len().max(1), t.ncols().max(1));
        let clamp = |(r, c): (usize, usize)| (r.min(nr - 1), c.min(nc - 1));
        let mut r = CellRange::span(clamp(self.anchor), clamp(self.head));
        match self.kind {
            CellSelKind::Rows => (r.left, r.right) = (0, nc - 1),
            CellSelKind::Cols => (r.top, r.bottom) = (0, nr - 1),
            CellSelKind::Range => {}
        }
        r
    }
}

/// Where a caret entering these blocks lands.
fn first_leaf(blocks: &[Block]) -> Option<BlockId> {
    let b = blocks.first()?;
    match &b.kind {
        k if k.has_text() => Some(b.id),
        BlockKind::Table(t) => t.cells().next().and_then(|(_, _, c)| first_leaf(&c.blocks)),
        k if k.is_container() => first_leaf(&b.children).or(Some(b.id)),
        _ => Some(b.id),
    }
}

/// The text blocks in a table's first row.
pub fn first_row_text(t: &Table) -> Vec<BlockId> {
    let mut out = vec![];
    t.cells().filter(|(r, _, _)| *r == 0).for_each(|(_, _, c)| text_blocks(&c.blocks, &mut out));
    out
}

fn text_blocks(blocks: &[Block], out: &mut Vec<BlockId>) {
    for b in blocks {
        if b.kind.has_text() {
            out.push(b.id);
        }
        text_blocks(&b.children, out);
        if let BlockKind::Table(t) = &b.kind {
            for (_, _, c) in t.cells() {
                text_blocks(&c.blocks, out);
            }
        }
    }
}

impl Core {
    pub fn table(&self, id: BlockId) -> Option<&Table> {
        match &self.block(id)?.kind {
            BlockKind::Table(t) => Some(t),
            _ => None,
        }
    }

    pub(super) fn table_mut(&mut self, id: BlockId) -> Option<&mut Table> {
        let p = self.path(id)?;
        match &mut block_at_mut(&mut self.doc.blocks, &p)?.kind {
            BlockKind::Table(t) => Some(t),
            _ => None,
        }
    }

    /// The innermost table cell holding `id`: (table, row, column).
    pub fn cell_of(&self, id: BlockId) -> Option<(BlockId, usize, usize)> {
        let p = self.path(id)?;
        let i = p.iter().rposition(|s| matches!(s, Seg::Cell(..)))?;
        let Seg::Cell(r, c, _) = p[i] else { return None };
        Some((block_at(&self.doc.blocks, &p[..i])?.id, r, c))
    }

    /// The selected cells' table and rectangle (merged cells included whole).
    pub fn cell_range(&self) -> Option<(BlockId, CellRange)> {
        let s = self.cell_sel?;
        let t = self.table(s.table)?;
        Some((s.table, t.expand(s.raw(t))))
    }

    /// Top-level blocks of the selected cells.
    pub fn cell_blocks(&self) -> Vec<BlockId> {
        let Some((id, r)) = self.cell_range() else { return vec![] };
        let t = self.table(id).unwrap();
        t.cells_in(r).into_iter().flat_map(|(row, col)| t.rows[row][col].blocks.iter().map(|b| b.id)).collect()
    }

    /// Every text block in the selected cells.
    pub fn cell_text_blocks(&self) -> Vec<BlockId> {
        let Some((id, r)) = self.cell_range() else { return vec![] };
        let t = self.table(id).unwrap();
        let mut out = vec![];
        for (row, col) in t.cells_in(r) {
            text_blocks(&t.rows[row][col].blocks, &mut out);
        }
        out
    }

    /// The selected cells as (row, column) origins.
    pub fn selected_cells(&self) -> Vec<(usize, usize)> {
        self.cell_range().and_then(|(id, r)| Some(self.table(id)?.cells_in(r))).unwrap_or_default()
    }

    /// The selection when it is one merged cell (拆分单元格).
    pub fn merged_selected(&self) -> Option<(BlockId, usize, usize)> {
        let (id, r) = self.cell_range()?;
        let t = self.table(id)?;
        match t.cells_in(r).as_slice() {
            &[(row, col)] if t.rows[row][col].colspan > 1 || t.rows[row][col].rowspan > 1 => Some((id, row, col)),
            _ => None,
        }
    }

    /// The first selected cell, whose style the toolbar shows.
    pub fn first_selected_cell(&self) -> Option<&TableCell> {
        let (id, _) = self.cell_range()?;
        let &(r, c) = self.selected_cells().first()?;
        Some(&self.table(id)?.rows[r][c])
    }

    /// Caret at the start of the cell covering slot (r, c), clamped to the grid.
    pub fn caret_in_cell(&mut self, table: BlockId, r: usize, c: usize) {
        let Some(t) = self.table(table) else { return };
        if t.rows.is_empty() || t.ncols() == 0 {
            return;
        }
        let (r, c) = t.origin(r.min(t.rows.len() - 1), c.min(t.ncols() - 1));
        if let Some(id) = first_leaf(&t.rows[r][c].blocks) {
            self.sel = Selection::caret(Pos::new(id, 0));
        }
    }

    pub fn select_cells(&mut self, s: CellSel) {
        self.block_sel = None;
        self.cell_sel = Some(s);
        self.caret_in_cell(s.table, s.anchor.0, s.anchor.1);
    }

    fn guard_pending_table_rows(&mut self, id: BlockId) -> bool {
        if self.table(id).is_some_and(Table::has_pending_revisions) { self.reject_track_edit(super::core::TrackEditError::PendingRowRevisions); true } else { false }
    }

    fn guard_selected_pending_table_rows(&mut self) -> bool {
        let table = self.cell_sel.map(|s| s.table).or_else(|| self.cell_of(self.sel.head.block).map(|(table, _, _)| table));
        table.is_some_and(|table| self.guard_pending_table_rows(table))
    }

    /// One undo step changing table `id`; false when it isn't a table.
    fn edit_table(&mut self, id: BlockId, f: impl FnOnce(&mut Table)) -> bool {
        if self.guard_pending_table_rows(id) { return false; }
        if self.doc.tracking.enabled { self.reject_track_edit(super::core::TrackEditError::Structure); return false; }
        if self.table(id).is_none() {
            return false;
        }
        self.checkpoint(EditKind::Other);
        let t = self.table_mut(id).unwrap();
        f(t);
        t.repair();
        true
    }

    /// Pasting exactly one table (empty paragraphs aside) into a table
    /// writes its cells from the selection's top-left (or the caret's) cell,
    /// adding rows and columns as needed, then selects them.
    pub(super) fn paste_table_matrix(&mut self, blocks: &[Block]) -> bool {
        let mut rest = blocks.iter().filter(|b| !(matches!(b.kind, BlockKind::Text) && b.text.is_empty() && b.children.is_empty()));
        let (Some(BlockKind::Table(src)), None) = (rest.next().map(|b| &b.kind), rest.next()) else { return false };
        let (table, r0, c0) = match self.cell_range() {
            Some((id, r)) => (id, r.top, r.left),
            None => match self.cell_of(self.sel.head.block) {
                Some(at) => at,
                None => return false,
            },
        };
        let (h, w) = (src.rows.len(), src.ncols());
        if h == 0 || w == 0 {
            return false;
        }
        if src.has_pending_revisions() || self.table(table).is_some_and(Table::has_pending_revisions) {
            self.reject_track_edit(super::core::TrackEditError::PendingRowRevisions);
            return true;
        }
        let src = src.clone();
        if !self.edit_table(table, |t| {
            while t.rows.len() < r0 + h {
                t.insert_row(t.rows.len());
            }
            while t.ncols() < c0 + w {
                t.insert_col(t.ncols());
            }
            for (r, c, cell) in src.cells() {
                let slot = &mut t.rows[r0 + r][c0 + c];
                if slot.is_covered() {
                    continue;
                }
                slot.blocks = cell.blocks.iter().map(|b| b.fresh_ids()).collect();
                if slot.blocks.is_empty() {
                    slot.blocks.push(Block::text(""));
                }
                if cell.bg.is_some() {
                    slot.bg = cell.bg.clone();
                }
            }
        }) { return true; }
        self.select_cells(CellSel { table, anchor: (r0, c0), head: (r0 + h - 1, c0 + w - 1), kind: CellSelKind::Range });
        true
    }

    /// A new row (or column) before boundary `at`; the caret goes into it.
    pub fn table_insert(&mut self, table: BlockId, cols: bool, at: usize) {
        if self.guard_pending_moves() { return; }
        let Some(t) = self.table(table) else { return };
        if t.has_pending_revisions() { self.reject_track_edit(super::core::TrackEditError::PendingRowRevisions); return; }
        let at = at.min(if cols { t.ncols() } else { t.rows.len() });
        if self.doc.tracking.enabled {
            if cols { self.track_column_edit(table, at..at + 1, true); return; }
            if cols || t.header_col || !super::core::rectangular_unmerged_table(t) || at < t.header_rows || self.path(table).is_none_or(|path| path.len() != 1) {
                self.reject_track_edit(super::core::TrackEditError::Structure);
                return;
            }
            let Some(id) = self.allocate_track_id() else { self.reject_track_edit(super::core::TrackEditError::IdExhausted); return };
            let revision = self.track_metadata(TrackKind::Ins, id);
            self.checkpoint_table_rows();
            let t = self.table_mut(table).unwrap();
            t.insert_row(at);
            t.row_revisions[at] = Some(revision);
        } else if !self.edit_table(table, |t| if cols { t.insert_col(at) } else { t.insert_row(at) }) {
            return;
        }
        self.cell_sel = None;
        if cols { self.caret_in_cell(table, 0, at) } else { self.caret_in_cell(table, at, 0) }
    }

    /// Deletes the selected rows / columns; all of them delete the table.
    pub fn table_delete_selected(&mut self) {
        if self.guard_pending_moves() { return; }
        let Some(s) = self.cell_sel else { return };
        self.table_delete_cells(s);
    }

    pub fn table_delete_row(&mut self, table: BlockId, row: usize) {
        self.table_delete_cells(CellSel { table, anchor: (row, 0), head: (row, 0), kind: CellSelKind::Rows });
    }

    fn table_delete_cells(&mut self, s: CellSel) {
        let Some(t) = self.table(s.table) else { return };
        let r = s.raw(t);
        let all = match s.kind {
            CellSelKind::Rows => r.top == 0 && r.bottom + 1 >= t.rows.len(),
            CellSelKind::Cols => r.left == 0 && r.right + 1 >= t.ncols(),
            CellSelKind::Range => return,
        };
        if all && self.doc.tracking.enabled { self.tracked_delete(Area::Blocks(vec![s.table]), EditKind::Other); return; }
        if t.has_pending_revisions() { self.reject_track_edit(super::core::TrackEditError::PendingRowRevisions); return; }
        if self.doc.tracking.enabled {
            if s.kind == CellSelKind::Cols { self.track_column_edit(s.table, r.left..r.right + 1, false); return; }
            if s.kind != CellSelKind::Rows || t.header_col || !super::core::rectangular_unmerged_table(t)
                || r.top < t.header_rows || self.path(s.table).is_none_or(|path| path.len() != 1)
            {
                self.reject_track_edit(super::core::TrackEditError::Structure);
                return;
            }
            let Some(id) = self.allocate_track_id() else { self.reject_track_edit(super::core::TrackEditError::IdExhausted); return };
            let revision = self.track_metadata(TrackKind::Del, id);
            self.checkpoint_table_rows();
            let t = self.table_mut(s.table).unwrap();
            for marker in &mut t.row_revisions[r.top..=r.bottom] { *marker = Some(revision.clone()); }
            self.select_cells(CellSel { table: s.table, anchor: (r.top, 0), head: (r.bottom, 0), kind: CellSelKind::Rows });
            return;
        }
        let first = t.cells().next().and_then(|(_, _, c)| first_leaf(&c.blocks));
        self.cell_sel = None;
        if all {
            // The unit after the table takes the first cell's place.
            let us = self.units();
            let i = first.and_then(|id| us.iter().position(|u| u.id == id));
            self.delete_block(s.table);
            let us = self.units();
            let target = i.and_then(|i| us.get(i)).or(us.last()).map(|u| u.id).unwrap_or(TITLE);
            self.sel = Selection::caret(Pos::new(target, 0));
            return;
        }
        self.edit_table(s.table, |t| match s.kind {
            CellSelKind::Rows => t.delete_rows(r.top..r.bottom + 1),
            _ => t.delete_cols(r.left..r.right + 1),
        });
        match s.kind {
            CellSelKind::Rows => self.caret_in_cell(s.table, r.top, 0),
            _ => self.caret_in_cell(s.table, 0, r.left),
        }
    }

    pub fn table_merge(&mut self) {
        if self.guard_selected_pending_table_rows() { return; }
        if self.doc.tracking.enabled { self.reject_track_edit(super::core::TrackEditError::Structure); return; }
        let Some((id, r)) = self.cell_range() else { return };
        if self.selected_cells().len() < 2 {
            return;
        }
        if !self.edit_table(id, |t| t.merge(r)) { return; }
        self.select_cells(CellSel { table: id, anchor: (r.top, r.left), head: (r.top, r.left), kind: CellSelKind::Range });
    }

    /// Splits the selected merged cell; the former span stays selected.
    pub fn table_unmerge(&mut self) {
        if self.guard_selected_pending_table_rows() { return; }
        if self.doc.tracking.enabled { self.reject_track_edit(super::core::TrackEditError::Structure); return; }
        let Some((id, r, c)) = self.merged_selected() else { return };
        let cell = &self.table(id).unwrap().rows[r][c];
        let head = (r + cell.rowspan as usize - 1, c + cell.colspan as usize - 1);
        if !self.edit_table(id, |t| t.unmerge(r, c)) { return; }
        self.select_cells(CellSel { table: id, anchor: (r, c), head, kind: CellSelKind::Range });
    }

    fn edit_cells(&mut self, f: impl Fn(&mut TableCell)) {
        let Some((id, _)) = self.cell_range() else { return };
        let cells = self.selected_cells();
        self.edit_table(id, |t| cells.iter().for_each(|&(r, c)| f(&mut t.rows[r][c])));
    }

    pub fn table_set_bg(&mut self, bg: Option<ColorName>) {
        self.edit_cells(|c| c.bg = bg.clone());
    }

    /// Cell border colour override (`border-color`); None back to the
    /// table's default hairline.
    pub fn table_set_border(&mut self, border: Option<ColorName>) {
        self.edit_cells(|c| c.border = border.clone());
    }

    /// 竖排文字 (`w:textDirection tbRl`) for the selected cells; false when
    /// nothing changes.
    pub fn table_set_vertical(&mut self, on: bool) -> bool {
        let Some((id, _)) = self.cell_range() else { return false };
        let cells = self.selected_cells();
        if self.table(id).is_none_or(|t| cells.iter().all(|&(r, c)| t.rows[r][c].vertical == on)) { return false; }
        self.edit_table(id, |t| cells.iter().for_each(|&(r, c)| t.rows[r][c].vertical = on))
    }

    /// "middle" / "bottom"; top is the default (None).
    pub fn table_set_valign(&mut self, v: Option<&str>) {
        self.edit_cells(|c| c.valign = v.map(str::to_string));
    }

    /// Empties the selected cells (Backspace, ⌘X); the selection stays.
    pub fn table_clear_cells(&mut self) {
        let Some(s) = self.cell_sel else { return };
        if self.doc.tracking.enabled {
            if !self.guard_pending_moves() { self.tracked_delete(Area::Cells(s.table, self.selected_cells()), EditKind::Other); }
            return;
        }
        if self.guard_selected_pending_table_rows() { return; }
        self.edit_cells(|c| c.blocks = vec![Block::text("")]);
        self.caret_in_cell(s.table, s.anchor.0, s.anchor.1);
    }

    /// Commits a column resize; false when nothing changed.
    pub fn table_set_width(&mut self, table: BlockId, col: usize, w: f32) -> bool {
        let w = w.max(Table::MIN_WIDTH).round();
        if self.table(table).and_then(|t| t.col_widths.get(col)).is_none_or(|x| *x == w) {
            return false;
        }
        self.edit_table(table, |t| t.col_widths[col] = w)
    }

    /// 均分列宽: every column gets the average width.
    pub fn table_distribute(&mut self, table: BlockId) {
        self.edit_table(table, |t| {
            let avg = t.col_widths.iter().sum::<f32>() / t.col_widths.len().max(1) as f32;
            t.col_widths.iter_mut().for_each(|w| *w = avg.round());
        });
    }

    pub fn table_toggle_header_row(&mut self, table: BlockId) {
        self.edit_table(table, |t| t.header_rows = if t.header_rows > 0 { 0 } else { 1 });
    }

    pub fn table_toggle_header_col(&mut self, table: BlockId) {
        self.edit_table(table, |t| t.header_col = !t.header_col);
    }

    /// 表格样式: sets, changes or (`None`) clears the table's built-in style,
    /// with its 标题行 count and 首列 flag. One undo step; false when nothing
    /// changes.
    pub fn set_table_look(&mut self, table: BlockId, f: impl FnOnce(&mut Option<crate::model::TableLook>, &mut usize, &mut bool)) -> bool {
        if self.guard_pending_table_rows(table) { return false; }
        if self.doc.tracking.enabled { self.reject_track_edit(super::core::TrackEditError::Formatting); return false; }
        let Some(b) = self.block(table) else { return false };
        let (BlockKind::Table(t), old) = (&b.kind, &b.ext) else { return false };
        let mut ext = old.as_deref().cloned().unwrap_or_default();
        let (mut rows, mut col) = (t.header_rows, t.header_col);
        f(&mut ext.table, &mut rows, &mut col);
        if ext.table.as_ref().is_some_and(|l| crate::table_style::table_style(&l.style).is_none() && l.style != crate::table_style::PLAIN) { ext.table = None; }
        let rows = rows.min(t.rows.len());
        let new = (ext != Default::default()).then(|| Box::new(ext));
        if new == *old && (rows, col) == (t.header_rows, t.header_col) { return false; }
        self.checkpoint(EditKind::Other);
        self.break_coalescing();
        if let Some(b) = self.block_mut(table) {
            b.ext = new;
            if let BlockKind::Table(t) = &mut b.kind { t.header_rows = rows; t.header_col = col; t.repair(); }
        }
        true
    }

    /// Moves the selected rows / columns before boundary `to`; they stay
    /// selected. False when that leaves them where they are.
    pub fn table_move_selected(&mut self, to: usize) -> bool {
        if self.guard_selected_pending_table_rows() { return false; }
        if self.doc.tracking.enabled { self.reject_track_edit(super::core::TrackEditError::Structure); return false; }
        let Some(s) = self.cell_sel else { return false };
        let Some((id, r)) = self.cell_range() else { return false };
        let cols = match s.kind {
            CellSelKind::Cols => true,
            CellSelKind::Rows => false,
            CellSelKind::Range => return false,
        };
        let (a, b) = if cols { (r.left, r.right) } else { (r.top, r.bottom) };
        if (a..=b + 1).contains(&to) {
            return false;
        }
        if !self.edit_table(id, |t| if cols { t.move_cols(a..b + 1, to) } else { t.move_rows(a..b + 1, to) }) { return false; }
        let (a, b) = if to < a { (to, to + b - a) } else { (to - (b + 1 - a), to - 1) };
        let (anchor, head) = if cols { ((0, a), (0, b)) } else { ((a, 0), (b, 0)) };
        self.select_cells(CellSel { table: id, anchor, head, kind: s.kind });
        true
    }

    /// The selected cells as a table of their own (copy).
    pub fn selected_cells_content(&self) -> Vec<Block> {
        let Some((id, r)) = self.cell_range() else { return vec![] };
        let Some(t) = self.table(id) else { return vec![] };
        let mut sub = Table { column_grid: t.column_grid.clone(), column_revisions: if t.has_column_revisions() { t.column_revisions[r.left..=r.right].to_vec() } else { vec![None; r.right - r.left + 1] },
            col_widths: t.col_widths[r.left..=r.right].to_vec(),
            col_aligns: if t.col_aligns.is_empty() { vec![] } else { t.col_aligns[r.left..=r.right].to_vec() },
            header_rows: if r.top == 0 { t.header_rows } else { 0 },
            header_col: t.header_col && r.left == 0,
            row_revisions: t.row_revisions[r.top..=r.bottom].to_vec(),
            rows: t.rows[r.top..=r.bottom].iter().map(|row| row[r.left..=r.right].to_vec()).collect(),
        };
        sub.repair();
        vec![Block::new(BlockKind::Table(sub), RichText::default()).fresh_ids()]
    }
}

#[cfg(test)]
mod tests {
    use super::{CellSel, CellSelKind};
    use crate::editor::core::{Core, Pos, ReviewKind, ReviewTarget, TrackEditError};
    use crate::model::*;

    fn row_marker(kind: TrackKind, id: &str) -> Tracked {
        Tracked { kind, id: id.into(), author: "Foreign".into(), date: "2026-02-03T04:06:00Z".into() }
    }

    #[test]
    fn tracked_table_row_insert_and_delete_review_undo_redo_preserve_content_and_selection() {
        for accept in [false, true] {
            let (mut c, table) = core_with(3, 2);
            c.set_tracking(true, "Ada");
            let before = c.doc.clone();
            let selection = c.sel;
            c.table_insert(table, false, 1);
            let inserted = c.doc.clone();
            let marker = c.table(table).unwrap().row_revisions[1].as_ref().unwrap().clone();
            assert_eq!(marker.kind, TrackKind::Ins);
            assert_eq!(marker.author, "Ada");
            assert!(!marker.id.is_empty() && !marker.date.is_empty());
            assert_eq!(c.cell_of(c.sel.head.block), Some((table, 1, 0)));
            assert_eq!(c.table(table).unwrap().rows[2][0].blocks[0].text.text, "10");
            let target = c.review_target_at(c.sel.head, Some(ReviewKind::TableRow)).unwrap();
            assert!(c.review_target(&target, accept));
            assert_eq!(c.table(table).unwrap().rows.len(), if accept { 4 } else { 3 });
            assert!(!c.table(table).unwrap().has_pending_revisions());
            let reviewed = c.doc.clone();
            assert!(c.undo()); assert_eq!(c.doc, inserted);
            assert!(c.undo()); assert_eq!(c.doc, before); assert_eq!(c.sel, selection);
            assert!(c.redo()); assert_eq!(c.doc, inserted);
            assert!(c.redo()); assert_eq!(c.doc, reviewed);

            let (mut c, table) = core_with(3, 2);
            c.set_tracking(true, "Ada");
            c.select_cells(CellSel { table, anchor: (1, 0), head: (2, 0), kind: CellSelKind::Rows });
            let before = c.doc.clone();
            let selected = c.cell_sel;
            c.table_delete_selected();
            let deleted = c.doc.clone();
            let t = c.table(table).unwrap();
            assert_eq!(t.rows.len(), 3);
            assert_eq!(t.rows[1][0].blocks[0].text.text, "10");
            assert_eq!(t.row_revisions[1], t.row_revisions[2]);
            let id = t.row_revisions[1].as_ref().unwrap().id.clone();
            assert!(c.review_by_id(ReviewKind::TableRow, &id, accept));
            assert_eq!(c.table(table).unwrap().rows.len(), if accept { 1 } else { 3 });
            assert!(!c.table(table).unwrap().has_pending_revisions());
            assert!(c.cell_of(c.sel.head.block).is_some());
            let reviewed = c.doc.clone();
            assert!(c.undo()); assert_eq!(c.doc, deleted);
            assert!(c.undo()); assert_eq!(c.doc, before); assert_eq!(c.cell_sel, selected);
            assert!(c.redo()); assert_eq!(c.doc, deleted);
            assert!(c.redo()); assert_eq!(c.doc, reviewed);
        }
    }

    #[test]
    fn tracked_table_row_empty_ids_are_position_scoped_and_other_kinds_are_untouched() {
        let (mut c, table) = core_with(4, 1);
        let baseline = c.table(table).unwrap().rows[0][0].blocks[0].id;
        let first = c.table(table).unwrap().rows[1][0].blocks[0].id;
        c.table_mut(table).unwrap().row_revisions = vec![None, Some(row_marker(TrackKind::Ins, "")), Some(row_marker(TrackKind::Ins, "")), Some(row_marker(TrackKind::Ins, "shared"))];
        let text = &mut c.table_mut(table).unwrap().rows[0][0].blocks[0].text;
        text.update_marks(0..text.len(), |marks| {
            marks.tracked = Some(row_marker(TrackKind::Ins, "shared"));
            marks.bold = true;
            marks.format_revision = Some(RunFormatRevision { metadata: RevisionMetadata { id: "shared".into(), author: "Ada".into(), date: "date".into() }, previous: Box::new(Marks::default()) });
        });
        assert!(!c.review_by_id(ReviewKind::TableRow, "", false));
        assert!(c.review_target(&ReviewTarget { position: Pos::new(first, 0), kind: ReviewKind::TableRow, id: "".into() }, false));
        assert_eq!(c.table(table).unwrap().rows.len(), 3);
        assert_eq!(c.table(table).unwrap().row_revisions[1].as_ref().unwrap().id, "");
        assert!(c.review_by_id(ReviewKind::TableRow, "shared", true));
        assert!(c.text_of(baseline).unwrap().spans().all(|(_, marks)| marks.tracked.is_some() && marks.format_revision.is_some()));
        assert!(c.has_tracked());
        let mut target = c.next_review(Pos::new(baseline, 0), None, true).unwrap();
        for _ in 0..4 { if target.kind == ReviewKind::TableRow { break; } target = c.next_review(target.position, Some(&target), true).unwrap(); }
        assert_eq!(target.kind, ReviewKind::TableRow);
        assert!(target.id.is_empty());
    }

    #[test]
    fn tracked_table_row_review_all_and_range_are_one_undo_step() {
        for range in [false, true] {
            let (mut c, table) = core_with(4, 1);
            c.table_mut(table).unwrap().row_revisions = vec![None, Some(row_marker(TrackKind::Del, "a")), Some(row_marker(TrackKind::Del, "b")), None];
            let from = Pos::new(c.table(table).unwrap().rows[1][0].blocks[0].id, 0);
            let to = Pos::new(c.table(table).unwrap().rows[2][0].blocks[0].id, 2);
            let before = c.doc.clone();
            if range { assert!(c.review_range(from, to, true) > 0); } else { assert!(c.review_all(true) > 0); }
            assert_eq!(c.table(table).unwrap().rows.len(), 2);
            assert_eq!(c.table(table).unwrap().rows[1][0].blocks[0].text.text, "30");
            assert!(c.undo()); assert_eq!(c.doc, before);
        }
    }

    #[test]
    fn tracked_table_row_review_removes_nested_content_only_with_its_containing_row() {
        let (mut c, table) = core_with(2, 1);
        let nested = Block::new(BlockKind::Table(Table { column_grid: None, column_revisions: vec![None; 1], col_widths: vec![100.], col_aligns: vec![], header_rows: 0, header_col: false, row_revisions: vec![None], rows: vec![vec![TableCell::empty()]] }), RichText::default());
        let nested_id = nested.id;
        let nested_text = match &nested.kind { BlockKind::Table(table) => table.rows[0][0].blocks[0].id, _ => unreachable!() };
        c.table_mut(table).unwrap().rows[1][0].blocks = vec![nested];
        c.table_mut(table).unwrap().row_revisions[1] = Some(row_marker(TrackKind::Ins, "row"));
        let text = &mut c.table_mut(table).unwrap().rows[0][0].blocks[0].text;
        text.update_marks(0..text.len(), |marks| marks.tracked = Some(row_marker(TrackKind::Ins, "neighbor")));
        c.select_cells(CellSel { table: nested_id, anchor: (0, 0), head: (0, 0), kind: CellSelKind::Range });
        let target = c.review_target_at(Pos::new(nested_text, 0), Some(ReviewKind::TableRow)).unwrap();
        assert_eq!(target.id, "row");
        assert_eq!(target.position, Pos::new(nested_text, 0));
        assert!(c.review_target(&target, false));
        assert!(c.table(nested_id).is_none());
        assert!(c.cell_sel.is_none());
        assert!(c.block(c.sel.head.block).is_some());
        assert!(c.table(table).unwrap().rows[0][0].blocks[0].text.spans().all(|(_, marks)| marks.tracked.as_ref().is_some_and(|revision| revision.id == "neighbor")));
        assert!(c.undo());
        assert!(c.table(nested_id).is_some());
        assert_eq!(c.cell_sel.unwrap().table, nested_id);
    }

    #[test]
    fn pending_row_refusal_reason_is_independent_of_tracking() {
        for tracking in [false, true] {
            for operation in 0..11 {
                let (mut core, table) = core_with(3, 2);
                core.set_tracking(true, "Ada"); core.table_insert(table, false, 1); core.set_tracking(tracking, "Ada");
                core.select_cells(CellSel { table, anchor: (0, 0), head: (1, 1), kind: CellSelKind::Rows });
                let before = (core.doc.clone(), core.sel, core.cell_sel);
                match operation {
                    0 => core.table_insert(table, false, 0), 1 => core.table_insert(table, true, 0), 2 => core.table_delete_selected(),
                    3 => core.table_merge(), 4 => core.table_unmerge(), 5 => core.table_clear_cells(), 6 => { core.table_move_selected(3); },
                    7 => core.table_toggle_header_row(table), 8 => { core.table_set_width(table, 0, 500.); }, 9 => core.table_distribute(table), _ => core.table_set_bg(None),
                }
                // (What is in the cells is not the structure: deleting that is recorded.)
                if tracking && operation == 5 { assert!(core.take_track_error().is_none() && core.review_all(false) > 0); continue }
                assert_eq!(core.take_track_error(), Some(TrackEditError::PendingRowRevisions), "{tracking} {operation}");
                assert_eq!((core.doc, core.sel, core.cell_sel), before);
            }
        }
        assert_eq!(TrackEditError::PendingRowRevisions.message(), ("表格中有待审的行或列修订，请先接受或拒绝后再修改表格结构", "This table has pending row or column revisions. Accept or reject them before changing its structure."));
    }

    #[test]
    fn tracked_table_row_unsafe_and_pending_structural_operations_are_atomic() {
        let (mut c, table) = core_with(3, 2);
        c.set_tracking(true, "Ada");
        c.table_mut(table).unwrap().header_rows = 1;
        c.select_cells(CellSel { table, anchor: (0, 0), head: (0, 0), kind: CellSelKind::Rows });
        let before = (c.doc.clone(), c.sel, c.cell_sel);
        c.table_insert(table, true, 1);
        assert!(c.table(table).unwrap().has_column_revisions());
        assert!(c.undo());
        assert_eq!((c.doc.clone(), c.sel, c.cell_sel), before);
        c.table_insert(table, false, 0);
        assert_eq!((c.doc.clone(), c.sel, c.cell_sel), before);
        assert_eq!(c.take_track_error(), Some(TrackEditError::Structure));
        c.table_delete_selected();
        assert_eq!((c.doc.clone(), c.sel, c.cell_sel), before);
        c.table_mut(table).unwrap().header_rows = 0;
        // All of its rows are the table, which is deleted as a whole.
        c.select_cells(CellSel { table, anchor: (0, 0), head: (2, 0), kind: CellSelKind::Rows });
        let before = (c.doc.clone(), c.sel, c.cell_sel);
        c.table_delete_selected();
        assert!(c.table(table).unwrap().whole_revision().is_some_and(|t| t.kind == TrackKind::Del) && c.cell_sel.is_none());
        assert!(c.undo());
        assert_eq!((c.doc.clone(), c.sel, c.cell_sel), before);
        c.table_mut(table).unwrap().merge(CellRange::span((1, 0), (1, 1)));
        let before = c.doc.clone();
        c.table_insert(table, false, 2); assert_eq!(c.doc, before);
        c.select_cells(CellSel { table, anchor: (1, 0), head: (1, 0), kind: CellSelKind::Rows });
        c.table_delete_selected(); assert_eq!(c.doc, before);

        let (mut c, table) = core_with(2, 2);
        c.set_tracking(true, "Ada"); c.table_insert(table, false, 1); c.set_tracking(false, "Ada");
        c.select_cells(CellSel { table, anchor: (0, 0), head: (1, 1), kind: CellSelKind::Range });
        let before = (c.doc.clone(), c.sel, c.cell_sel);
        c.table_insert(table, false, 0); c.table_insert(table, true, 0); c.table_merge(); c.table_unmerge();
        assert_eq!((c.doc.clone(), c.sel, c.cell_sel), before);
    }

    #[test]
    fn row_revision_tables_cannot_be_moved_under_other_blocks() {
        use super::super::core::DropPlace;
        let (mut core, table) = core_with(2, 1);
        core.set_tracking(true, "Ada"); core.table_insert(table, false, 1); core.set_tracking(false, "Ada");
        let child = Block::text("child"); let child_id = child.id;
        let list = Block::new(BlockKind::Bullet, RichText::plain("list")).with_children(vec![child]); let list_id = list.id;
        core.doc.blocks.push(list);
        let before = core.doc.clone();
        assert!(!core.move_blocks(&[table], list_id, DropPlace::FirstChild)); assert_eq!(core.doc, before);
        assert!(!core.move_blocks(&[table], child_id, DropPlace::Before)); assert_eq!(core.doc, before);
        core.move_block(table, child_id, true); assert_eq!(core.doc, before);
        core.insert_blocks_at(vec![before.blocks[0].clone()], child_id, DropPlace::After); assert_eq!(core.doc, before);
        assert!(core.move_blocks(&[table], list_id, DropPlace::After));
        assert!(crate::docxml::parse(&crate::docxml::serialize(&core.doc)).is_ok());
    }

    #[test]
    fn tracked_row_revisions_refuse_header_columns_without_mutation() {
        use super::super::core::TrackEditError;
        let (mut core, table) = core_with(2, 1); core.table_mut(table).unwrap().header_col = true; core.set_tracking(true, "Ada");
        for row in [0, 1] {
            core.select_cells(CellSel { table, anchor: (row, 0), head: (row, 0), kind: CellSelKind::Rows });
            let before = (core.doc.clone(), core.sel, core.cell_sel);
            core.table_insert(table, false, row); assert_eq!(core.take_track_error(), Some(TrackEditError::Structure));
            core.table_delete_selected(); assert_eq!(core.take_track_error(), Some(TrackEditError::Structure));
            assert_eq!((core.doc.clone(), core.sel, core.cell_sel), before);
        }
    }

    #[test]
    fn row_revisions_warn_before_legacy_export_and_clear_after_review() {
        let (mut core, table) = core_with(2, 1);
        for kind in [pureoffice_opc::FileKind::Doc, pureoffice_opc::FileKind::Rtf] { assert!(!crate::compatibility::report(&core.doc, kind).has("writer.revisions")); }
        core.set_tracking(true, "Ada"); core.table_insert(table, false, 1);
        let before = core.doc.clone();
        for kind in [pureoffice_opc::FileKind::Doc, pureoffice_opc::FileKind::Rtf] { assert!(crate::compatibility::report(&core.doc, kind).has("writer.revisions")); }
        assert!(crate::compatibility::report(&core.doc, pureoffice_opc::FileKind::Docx).is_empty()); assert_eq!(core.doc, before);
        core.review_all(true); assert!(!crate::compatibility::report(&core.doc, pureoffice_opc::FileKind::Rtf).has("writer.revisions"));
    }

    #[test]
    fn row_revision_navigation_uses_atomic_first_cell_positions() {
        use super::super::core::ReviewKind;
        let (mut core, table) = core_with(2, 1);
        core.set_tracking(true, "Ada"); core.table_insert(table, false, 1);
        let image = crate::docxml::parse("<img src=\"image.png\"/>").unwrap().blocks.remove(0); let image_id = image.id;
        core.table_mut(table).unwrap().rows[1][0].blocks = vec![image, Block::text("tail")];
        let start = core.table(table).unwrap().rows[0][0].blocks[0].id;
        let after = core.doc.blocks.last_mut().unwrap();
        let text_id = after.id; let mut text = RichText::default(); text.push("after", Marks { tracked: Some(Tracked { kind: TrackKind::Ins, id: "30".into(), author: "Ada".into(), date: String::new() }), ..Default::default() }); after.text = text;
        let forward = core.next_review(Pos::new(start, 0), None, true).unwrap();
        assert_eq!((forward.kind, forward.position), (ReviewKind::TableRow, Pos::new(image_id, 0)));
        assert_eq!(core.next_review(Pos::new(start, 0), None, false).unwrap().position, Pos::new(text_id, 0));
        assert_eq!(core.next_review(forward.position, Some(&forward), true).unwrap().position, Pos::new(text_id, 0));
    }

    #[test]
    fn table_row_revision_range_covers_later_cells_and_blocks() {
        for accept in [false, true] {
            let (mut core, table) = core_with(3, 2);
            let later = Block::text("later paragraph");
            let later_id = later.id;
            let nested_text = Block::text("nested paragraph");
            let nested_id = nested_text.id;
            let nested = Block::new(BlockKind::Table(Table {
                column_grid: None, column_revisions: vec![None],
                col_widths: vec![100.], col_aligns: vec![], header_rows: 0, header_col: false, row_revisions: vec![None],
                rows: vec![vec![TableCell { blocks: vec![nested_text], ..TableCell::empty() }]],
            }), RichText::default());
            let t = core.table_mut(table).unwrap();
            t.rows[1][1].blocks.extend([later, nested]);
            let second_cell = t.rows[1][1].blocks[0].id;
            let next_row = t.rows[2][0].blocks[0].id;
            t.row_revisions[1] = Some(row_marker(TrackKind::Del, "one"));
            t.row_revisions[2] = Some(row_marker(TrackKind::Del, "two"));
            for (start, end) in [(second_cell, Pos::new(second_cell, 1)), (later_id, Pos::new(later_id, 1)),
                (nested_id, Pos::new(nested_id, 1)), (later_id, Pos::new(next_row, 0))]
            {
                assert_eq!(core.review_range(Pos::new(start, 0), end, accept), 1, "range missed revised row outside first cell");
                assert!(core.table(table).unwrap().row_revisions.iter().flatten().all(|marker| marker.id == "two"));
                assert!(core.undo());
            }
        }
    }

    #[test]
    fn table_row_revision_range_excludes_unselected_start() {
        for reverse in [false, true] {
            let (mut core, table) = core_with(3, 2);
            let data = core.table_mut(table).unwrap();
            data.row_revisions[1] = Some(row_marker(TrackKind::Del, "1"));
            let last = &data.rows[1][1].blocks[0];
            let start = Pos::new(last.id, last.text.text.len());
            let end = Pos::new(data.rows[2][0].blocks[0].id, 1);
            let (from, to) = if reverse { (end, start) } else { (start, end) };
            let before = core.doc.clone();
            assert_eq!(core.review_range(from, to, true), 0);
            assert_eq!(core.doc, before);
        }
    }

    #[test]
    fn table_row_revision_range_does_not_select_blank_cell_boundary() {
        for at_start in [false, true] {
            let (mut core, table) = core_with(3, 2);
            let data = core.table_mut(table).unwrap();
            data.row_revisions[1] = Some(row_marker(TrackKind::Del, "1"));
            let (row, col) = if at_start { (2, 0) } else { (0, 1) };
            let selected = &data.rows[row][col].blocks[0];
            let outside = Pos::new(selected.id, if at_start { 1 } else { 0 });
            let inside = &mut data.rows[1][usize::from(at_start)].blocks[0];
            *inside = Block::text("");
            let boundary = Pos::new(inside.id, 0);
            let (start, end) = if at_start { (boundary, outside) } else { (outside, boundary) };
            let before = core.doc.clone();
            assert_eq!(core.review_range(start, end, true), 0, "blank boundary at start: {at_start}");
            assert_eq!(core.doc, before);
        }
    }

    #[test]
    fn table_row_revision_range_includes_blank_final_row() {
        for accept in [false, true] {
            let (mut core, table) = core_with(2, 1);
            core.doc.blocks.pop();
            let data = core.table_mut(table).unwrap();
            data.row_revisions[1] = Some(row_marker(TrackKind::Del, "1"));
            data.rows[1][0].blocks = vec![Block::text("")];
            let start = data.rows[0][0].blocks[0].id;
            let end = data.rows[1][0].blocks[0].id;
            let before = core.doc.clone();
            assert_eq!(core.review_range(Pos::new(start, 0), Pos::new(end, 0), accept), 1);
            assert_eq!(core.table(table).unwrap().rows.len(), if accept { 1 } else { 2 });
            assert!(!core.has_tracked());
            assert!(core.undo());
            assert_eq!(core.doc, before);
        }
    }

    #[test]
    fn table_row_revision_range_includes_blank_row_when_selection_crosses_its_end() {
        for accept in [false, true] {
            let (mut core, table) = core_with(3, 1);
            let data = core.table_mut(table).unwrap();
            data.row_revisions[1] = Some(row_marker(TrackKind::Del, "1"));
            data.rows[1][0].blocks = vec![Block::text("")];
            let start = Pos::new(data.rows[1][0].blocks[0].id, 0);
            let end = Pos::new(data.rows[2][0].blocks[0].id, 0);
            let before = core.doc.clone();
            assert_eq!(core.review_range(start, end, accept), 1);
            assert_eq!(core.table(table).unwrap().rows.len(), if accept { 2 } else { 3 });
            assert!(core.undo());
            assert_eq!(core.doc, before);
        }
    }

    fn core_with(nr: usize, nc: usize) -> (Core, BlockId) {
        let t = Table { column_grid: None, column_revisions: vec![None; nc],
            col_widths: vec![Table::DEFAULT_WIDTH; nc],
            col_aligns: vec![],
            header_rows: 0,
            header_col: false,
            row_revisions: vec![None; nr],
            rows: (0..nr)
                .map(|r| (0..nc).map(|c| TableCell { blocks: vec![Block::text(&format!("{r}{c}"))], ..TableCell::empty() }).collect())
                .collect(),
        };
        let b = Block::new(BlockKind::Table(t), RichText::default());
        let id = b.id;
        let core = Core::new(Document { title: RichText::plain("t"), blocks: vec![b, Block::text("after")], ..Default::default() });
        (core, id)
    }

    fn aligned_core() -> (Core, BlockId) {
        let aligns = [Align::Left, Align::Center, Align::Right];
        let rows: Vec<_> = (0..3).map(|r| (0..3).map(|c| {
            let mut cell = TableCell { blocks: vec![Block::text(&format!("{r}{c}"))], ..TableCell::empty() };
            cell.blocks[0].align = aligns[c];
            cell
        }).collect()).collect();
        let t = Table { column_grid: None, column_revisions: vec![None; 3], col_widths: vec![100.; 3], col_aligns: vec![Some(Align::Left), Some(Align::Center), Some(Align::Right)], header_rows: 1, header_col: false, row_revisions: vec![None; rows.len()], rows };
        let b = Block::new(BlockKind::Table(t), RichText::default());
        let id = b.id;
        let core = Core::new(Document { blocks: vec![b, Block::text("after")], ..Default::default() });
        (core, id)
    }

    fn table_in(doc: &Document) -> &Table {
        doc.blocks.iter().find_map(|b| if let BlockKind::Table(t) = &b.kind { Some(t) } else { None }).unwrap()
    }

    #[test]
    fn aligned_column_metadata_follows_core_structure_history_copy_and_docxml() {
        let (mut c, id) = aligned_core();
        let original = vec![Some(Align::Left), Some(Align::Center), Some(Align::Right)];
        c.table_insert(id, true, 1);
        let inserted = vec![Some(Align::Left), None, Some(Align::Center), Some(Align::Right)];
        assert_eq!(c.table(id).unwrap().col_aligns, inserted);
        assert_eq!(c.table(id).unwrap().col_aligns.len(), c.table(id).unwrap().ncols());
        assert!(c.undo());
        assert_eq!(c.table(id).unwrap().col_aligns, original);
        assert!(c.redo());
        assert_eq!(c.table(id).unwrap().col_aligns, inserted);

        c.select_cells(CellSel { table: id, anchor: (0, 1), head: (0, 1), kind: CellSelKind::Cols });
        c.table_delete_selected();
        assert_eq!(c.table(id).unwrap().col_aligns, original);
        assert!(c.undo());
        assert_eq!(c.table(id).unwrap().col_aligns, inserted);
        assert!(c.redo());
        assert_eq!(c.table(id).unwrap().col_aligns, original);

        c.select_cells(CellSel { table: id, anchor: (0, 1), head: (0, 1), kind: CellSelKind::Cols });
        assert!(c.table_move_selected(3));
        let moved = vec![Some(Align::Left), Some(Align::Right), Some(Align::Center)];
        assert_eq!(c.table(id).unwrap().col_aligns, moved);
        assert_eq!(c.table(id).unwrap().col_aligns.len(), c.table(id).unwrap().ncols());
        c.select_cells(CellSel { table: id, anchor: (0, 1), head: (1, 2), kind: CellSelKind::Range });
        let copied = c.selected_cells_content();
        let BlockKind::Table(copy) = &copied[0].kind else { panic!() };
        assert_eq!(copy.col_aligns, vec![Some(Align::Right), Some(Align::Center)]);
        assert_eq!(copy.col_aligns.len(), copy.ncols());

        c.select_cells(CellSel { table: id, anchor: (0, 1), head: (0, 2), kind: CellSelKind::Range });
        c.table_merge();
        assert_eq!(c.table(id).unwrap().col_aligns, moved);
        assert!(c.undo());
        assert_eq!(c.table(id).unwrap().col_aligns, moved);
        assert!(c.redo());
        assert_eq!(c.table(id).unwrap().col_aligns, moved);
        c.select_cells(CellSel { table: id, anchor: (0, 1), head: (0, 1), kind: CellSelKind::Range });
        c.table_unmerge();
        assert_eq!(c.table(id).unwrap().col_aligns, moved);
        assert_eq!(c.table(id).unwrap().rows[0][2].blocks[0].align, Align::Center);
        assert!(c.undo());
        assert_eq!(c.table(id).unwrap().col_aligns, moved);
        assert!(c.redo());
        assert_eq!(c.table(id).unwrap().col_aligns, moved);

        let roundtrip = crate::docxml::parse(&crate::docxml::serialize(&c.doc)).unwrap();
        let t = table_in(&roundtrip);
        assert_eq!(t.col_aligns, moved);
        assert_eq!(t.col_aligns.len(), t.ncols());

        let (mut plain, id) = core_with(2, 2);
        assert!(plain.table(id).unwrap().col_aligns.is_empty());
        let ids: Vec<BlockId> = plain.table(id).unwrap().rows.iter().map(|row| row[0].blocks[0].id).collect();
        plain.set_align(&ids, Align::Center);
        assert_eq!(plain.table(id).unwrap().col_aligns, vec![Some(Align::Center), None]);
        plain.select_cells(CellSel { table: id, anchor: (0, 0), head: (0, 0), kind: CellSelKind::Cols });
        plain.table_delete_selected();
        assert!(plain.table(id).unwrap().col_aligns.is_empty());
        assert!(plain.undo());
        assert_eq!(plain.table(id).unwrap().col_aligns, vec![Some(Align::Center), None]);
        assert!(plain.redo());
        assert!(plain.table(id).unwrap().col_aligns.is_empty());
        let roundtrip = crate::docxml::parse(&crate::docxml::serialize(&plain.doc)).unwrap();
        assert!(table_in(&roundtrip).col_aligns.is_empty());
    }

    #[test]
    fn core_alignment_syncs_gfm_columns_and_inserted_rows() {
        let (mut c, id) = aligned_core();
        let ids: Vec<BlockId> = c.table(id).unwrap().rows.iter().map(|row| row[1].blocks[0].id).collect();
        c.set_align(&ids, Align::Right);
        let aligned = vec![Some(Align::Left), Some(Align::Right), Some(Align::Right)];
        assert_eq!(c.table(id).unwrap().col_aligns, aligned);
        assert!(crate::markdown::to_markdown(&c.doc).contains("| :--- | ---: | ---: |"));

        c.table_insert(id, false, 1);
        let t = c.table(id).unwrap();
        assert_eq!(t.col_aligns, aligned);
        assert_eq!(t.col_aligns.len(), t.ncols());
        assert_eq!(t.rows[1].iter().map(|cell| cell.blocks[0].align).collect::<Vec<_>>(), vec![Align::Left, Align::Right, Align::Right]);
        let roundtrip = crate::docxml::parse(&crate::docxml::serialize(&c.doc)).unwrap();
        let t = table_in(&roundtrip);
        assert_eq!(t.col_aligns, aligned);
        assert_eq!(t.rows[1].iter().map(|cell| cell.blocks[0].align).collect::<Vec<_>>(), vec![Align::Left, Align::Right, Align::Right]);
        assert!(crate::markdown::to_markdown(&roundtrip).contains("| :--- | ---: | ---: |"));

        assert!(c.undo());
        assert_eq!(c.table(id).unwrap().col_aligns, aligned);
        assert!(c.undo());
        assert_eq!(c.table(id).unwrap().col_aligns, vec![Some(Align::Left), Some(Align::Center), Some(Align::Right)]);
        assert!(c.redo());
        assert_eq!(c.table(id).unwrap().col_aligns, aligned);
        assert!(c.redo());
        assert_eq!(c.table(id).unwrap().rows[1].iter().map(|cell| cell.blocks[0].align).collect::<Vec<_>>(), vec![Align::Left, Align::Right, Align::Right]);

        let mixed = c.table(id).unwrap().rows[0][1].blocks[0].id;
        c.set_align(&[mixed], Align::Left);
        assert_eq!(c.table(id).unwrap().col_aligns, vec![Some(Align::Left), None, Some(Align::Right)]);
        assert!(crate::markdown::to_markdown(&c.doc).contains("| :--- | --- | ---: |"));
        let roundtrip = crate::docxml::parse(&crate::docxml::serialize(&c.doc)).unwrap();
        assert_eq!(table_in(&roundtrip).col_aligns, vec![Some(Align::Left), None, Some(Align::Right)]);
    }

    /// `word/document.xml` of an export, for the grid/merge assertions.
    fn export_document_xml(c: &Core) -> String {
        use std::io::Read as _;
        let out = crate::docx::export(&c.doc, &crate::docx::Options::default());
        let mut zip = zip::ZipArchive::new(std::io::Cursor::new(out.bytes)).expect("zip");
        let mut f = zip.by_name("word/document.xml").expect("document.xml");
        let mut s = String::new();
        f.read_to_string(&mut s).expect("read");
        s
    }

    fn text(c: &Core, id: BlockId, r: usize, col: usize) -> String {
        c.table(id).unwrap().rows[r][col].blocks.iter().map(|b| b.text.text.clone()).collect::<Vec<_>>().join("|")
    }

    #[test]
    fn bar_selection_covers_whole_rows_and_columns() {
        let (mut c, id) = core_with(3, 3);
        c.select_cells(CellSel { table: id, anchor: (1, 0), head: (2, 0), kind: CellSelKind::Rows });
        assert_eq!(c.selected_cells().len(), 6);
        assert_eq!(c.text_of(c.sel.head.block).unwrap().text, "10");
        c.select_cells(CellSel { table: id, anchor: (0, 2), head: (0, 2), kind: CellSelKind::Cols });
        assert_eq!(c.selected_cells(), vec![(0, 2), (1, 2), (2, 2)]);
    }

    #[test]
    fn delete_rows_and_whole_table() {
        let (mut c, id) = core_with(3, 2);
        c.select_cells(CellSel { table: id, anchor: (0, 0), head: (1, 0), kind: CellSelKind::Rows });
        c.table_delete_selected();
        assert_eq!(c.table(id).unwrap().rows.len(), 1);
        assert_eq!(text(&c, id, 0, 0), "20");
        c.select_cells(CellSel { table: id, anchor: (0, 0), head: (0, 1), kind: CellSelKind::Cols });
        c.table_delete_selected();
        assert!(c.table(id).is_none());
        assert_eq!(c.text_of(c.sel.head.block).unwrap().text, "after");
    }

    #[test]
    fn merged_table_exports_grid_span_and_v_merge() {
        let (mut c, id) = core_with(2, 2);
        let t = c.table(id).unwrap();
        let range = CellRange::span((0, 0), (1, 1));
        assert_eq!(t.rows.len(), range.bottom + 1);
        c.select_cells(CellSel { table: id, anchor: (0, 0), head: (1, 1), kind: CellSelKind::Range });
        c.table_merge();
        // Model: one span, the other three slots covered.
        let t = c.table(id).unwrap();
        assert_eq!((t.rows[0][0].colspan, t.rows[0][0].rowspan), (2, 2));
        assert!(t.rows[0][1].is_covered() && t.rows[1][0].is_covered() && t.rows[1][1].is_covered());
        // Export: gridSpan + vMerge land in the DOCX body.
        let xml = export_document_xml(&c);
        assert!(xml.contains("<w:gridSpan w:val=\"2\"/>"), "no gridSpan in {xml}");
        assert!(xml.contains("<w:vMerge w:val=\"restart\"/>"), "no vMerge restart in {xml}");
        // Split restores the slots and the export loses both markers.
        c.select_cells(CellSel { table: id, anchor: (0, 0), head: (0, 0), kind: CellSelKind::Range });
        c.table_unmerge();
        let xml = export_document_xml(&c);
        assert!(!xml.contains("w:gridSpan") && !xml.contains("w:vMerge"), "markers survived split: {xml}");
    }

    #[test]
    fn merge_and_split() {
        let (mut c, id) = core_with(2, 3);
        c.select_cells(CellSel { table: id, anchor: (0, 0), head: (1, 1), kind: CellSelKind::Range });
        c.table_merge();
        let t = c.table(id).unwrap();
        assert_eq!((t.rows[0][0].rowspan, t.rows[0][0].colspan), (2, 2));
        assert_eq!(text(&c, id, 0, 0), "00|01|10|11");
        assert_eq!(c.merged_selected(), Some((id, 0, 0)));
        c.table_unmerge();
        assert_eq!(c.selected_cells().len(), 4);
        assert_eq!(text(&c, id, 1, 1), "");
        assert!(c.undo() && c.undo());
        assert_eq!(text(&c, id, 1, 1), "11");
    }

    #[test]
    fn insert_puts_caret_in_new_cells() {
        let (mut c, id) = core_with(2, 2);
        c.table_insert(id, true, 1);
        assert_eq!(c.table(id).unwrap().ncols(), 3);
        assert_eq!(c.cell_of(c.sel.head.block), Some((id, 0, 1)));
        c.table_insert(id, false, 2);
        assert_eq!(c.table(id).unwrap().rows.len(), 3);
        assert_eq!(c.cell_of(c.sel.head.block), Some((id, 2, 0)));
    }

    #[test]
    fn cell_styles_widths_and_headers() {
        let (mut c, id) = core_with(2, 2);
        c.select_cells(CellSel { table: id, anchor: (0, 0), head: (0, 1), kind: CellSelKind::Range });
        c.table_set_bg(Some(ColorName("light-blue".into())));
        c.table_set_valign(Some("middle"));
        let t = c.table(id).unwrap();
        assert!(t.rows[0][1].bg.is_some() && t.rows[1][0].bg.is_none());
        assert_eq!(t.rows[0][0].valign.as_deref(), Some("middle"));
        assert!(c.table_set_width(id, 0, 20.));
        assert_eq!(c.table(id).unwrap().col_widths[0], Table::MIN_WIDTH);
        c.table_distribute(id);
        assert_eq!(c.table(id).unwrap().col_widths, vec![75., 75.]);
        c.table_toggle_header_row(id);
        c.table_toggle_header_col(id);
        let t = c.table(id).unwrap();
        assert!(t.header_rows == 1 && t.header_col);
    }

    #[test]
    fn clear_and_copy_cells() {
        let (mut c, id) = core_with(2, 2);
        c.select_cells(CellSel { table: id, anchor: (1, 0), head: (1, 1), kind: CellSelKind::Range });
        let copied = c.selected_cells_content();
        let BlockKind::Table(t) = &copied[0].kind else { panic!() };
        assert_eq!((t.rows.len(), t.ncols()), (1, 2));
        assert_eq!(t.rows[0][1].blocks[0].text.text, "11");
        c.table_clear_cells();
        assert_eq!(text(&c, id, 1, 1), "");
        assert_eq!(text(&c, id, 0, 1), "01");
        assert!(c.cell_sel.is_some());
        assert_eq!(c.cell_text_blocks().len(), 2);
    }

    #[test]
    fn move_rows_and_columns() {
        let (mut c, id) = core_with(4, 3);
        c.select_cells(CellSel { table: id, anchor: (0, 0), head: (1, 0), kind: CellSelKind::Rows });
        // Next to themselves: nothing moves.
        assert!(!c.table_move_selected(2));
        assert!(c.table_move_selected(4));
        assert_eq!((text(&c, id, 0, 0), text(&c, id, 2, 1), text(&c, id, 3, 2)), ("20".into(), "01".into(), "12".into()));
        assert_eq!(c.cell_range().map(|(_, r)| (r.top, r.bottom)), Some((2, 3)));
        c.select_cells(CellSel { table: id, anchor: (0, 2), head: (0, 2), kind: CellSelKind::Cols });
        c.table_set_width(id, 2, 180.);
        assert!(c.table_move_selected(0));
        let t = c.table(id).unwrap();
        assert_eq!(t.col_widths, vec![180., 100., 100.]);
        assert_eq!((text(&c, id, 0, 0), text(&c, id, 0, 1)), ("22".into(), "20".into()));
        assert_eq!(c.cell_range().map(|(_, r)| (r.left, r.right)), Some((0, 0)));
        assert!(c.undo());
        assert_eq!(text(&c, id, 0, 0), "20");
    }

    #[test]
    fn moved_rows_keep_merged_cells() {
        let (mut c, id) = core_with(4, 2);
        c.select_cells(CellSel { table: id, anchor: (2, 0), head: (3, 0), kind: CellSelKind::Range });
        c.table_merge();
        // Selecting row 3 takes in row 2, which the merged cell spans.
        c.select_cells(CellSel { table: id, anchor: (3, 0), head: (3, 0), kind: CellSelKind::Rows });
        assert!(c.table_move_selected(0));
        let t = c.table(id).unwrap();
        assert_eq!((t.rows[0][0].rowspan, t.rows[1][0].is_covered()), (2, true));
        assert_eq!((text(&c, id, 0, 0), text(&c, id, 0, 1), text(&c, id, 2, 0)), ("20|30".into(), "21".into(), "00".into()));
    }
}
