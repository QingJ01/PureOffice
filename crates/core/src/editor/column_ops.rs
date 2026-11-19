use super::core::{Core, Pos, ReviewKind, ReviewTarget, TrackEditError, first_block_id, rectangular_unmerged_table};
use crate::model::*;

fn block_targets(blocks: &[Block], id: &str, out: &mut Vec<ReviewTarget>) {
    for block in blocks {
        out.push(ReviewTarget { position: Pos::new(block.id, 0), kind: ReviewKind::TableColumn, id: id.into() });
        block_targets(&block.children, id, out);
        if let BlockKind::Table(table) = &block.kind { for cell in table.rows.iter().flatten() { block_targets(&cell.blocks, id, out); } }
    }
}

pub(super) fn targets(blocks: &[Block], out: &mut Vec<ReviewTarget>) {
    for block in blocks {
        if let BlockKind::Table(table) = &block.kind {
            for (col, revision) in table.column_revisions.iter().enumerate() {
                if let Some(revision) = revision {
                    for row in &table.rows {
                        if let Some(position) = row.get(col).and_then(|cell| first_block_id(&cell.blocks)) {
                            out.push(ReviewTarget { position: Pos::new(position, 0), kind: ReviewKind::TableColumn, id: revision.metadata.id.clone() });
                            block_targets(&row[col].blocks, &revision.metadata.id, out);
                        }
                    }
                }
            }
        }
    }
}

impl Core {
    pub(super) fn track_column_edit(&mut self, id: BlockId, range: std::ops::Range<usize>, insert: bool) {
        let Some(table) = self.table(id) else { return };
        if table.has_pending_revisions() { self.reject_track_edit(TrackEditError::PendingRowRevisions); return; }
        if table.header_col || !rectangular_unmerged_table(table) || self.path(id).is_none_or(|path| path.len() != 1)
            || table.header_rows > table.rows.len() || (!table.col_aligns.is_empty() && table.col_aligns.len() != table.ncols()) || table.rows.iter().flatten().any(|cell| cell.blocks.is_empty())
            || table.col_widths.iter().any(|width| !width.is_finite() || *width <= 0. || *width != crate::page::px_to_twips(*width) as f32 / 15.)
            || (!insert && (range.is_empty() || range.end > table.ncols() || range.len() >= table.ncols()))
        { self.reject_track_edit(TrackEditError::Structure); return; }
        let previous: Vec<_> = table.col_widths.iter().map(|width| crate::page::px_to_twips(*width)).collect();
        let rows = table.rows.len();
        let Some(group) = self.allocate_track_id() else { self.reject_track_edit(TrackEditError::IdExhausted); return };
        let tracked = self.track_metadata(if insert { TrackKind::Ins } else { TrackKind::Del }, group.clone());
        let metadata = RevisionMetadata { id: group.clone(), author: tracked.author, date: tracked.date };
        if ![&metadata.author, &metadata.date].iter().all(|value| value.chars().all(|c| c >= ' ' && !matches!(c, '\u{fffe}' | '\u{ffff}'))) { self.reject_track_edit(TrackEditError::Structure); return; }
        let mut revisions = Vec::new();
        for _ in range.clone() {
            let mut cell_ids = Vec::new();
            for _ in 0..rows {
                let Some(id) = self.allocate_track_id() else { self.reject_track_edit(TrackEditError::IdExhausted); return };
                cell_ids.push(id);
            }
            revisions.push(ColumnRevision { metadata: metadata.clone(), deleted: !insert, cell_ids });
        }
        self.checkpoint_table_rows();
        let table = self.table_mut(id).unwrap();
        if insert { table.insert_col(range.start); }
        table.column_revisions.resize(table.ncols(), None);
        for (col, revision) in range.clone().zip(revisions) { table.column_revisions[col] = Some(revision); }
        let current = table.col_widths.iter().map(|width| crate::page::px_to_twips(*width)).collect();
        table.column_grid = Some(ColumnGrid { id: group, previous, current });
        self.cell_sel = None;
        self.caret_in_cell(id, 0, range.start);
    }

    pub(super) fn review_columns(&mut self, group: &str, accept: bool) -> bool {
        if group.is_empty() { return false; }
        if crate::column_revision::validate(&self.doc).is_err() { self.reject_track_edit(TrackEditError::Structure); return false; }
        let Some(id) = self.doc.blocks.iter().find_map(|block| match &block.kind { BlockKind::Table(table) if table.column_grid.as_ref().is_some_and(|grid| grid.id == group) => Some(block.id), _ => None }) else { return false };
        let table = self.table(id).unwrap();
        if !table.column_revision_shape_valid() { self.reject_track_edit(TrackEditError::Structure); return false; }
        let deleted = table.column_revisions.iter().flatten().next().unwrap().deleted;
        let remove = deleted == accept;
        let cols: Vec<_> = table.column_revisions.iter().enumerate().filter_map(|(col, revision)| revision.is_some().then_some(col)).collect();
        let selected = self.cell_sel.is_some_and(|selection| selection.table == id) || self.cell_of(self.sel.head.block).is_some_and(|(table, _, _)| table == id);
        self.checkpoint_table_rows();
        let table = self.table_mut(id).unwrap();
        let grid = table.column_grid.take().unwrap();
        table.column_revisions.fill(None);
        if remove { for &col in cols.iter().rev() { table.delete_cols(col..col + 1); } }
        if !accept { table.col_widths = grid.previous.iter().map(|width| *width as f32 / 15.).collect(); }
        if selected { self.cell_sel = None; self.caret_in_cell(id, 0, cols[0]); }
        if self.cell_sel.is_some_and(|selection| self.table(selection.table).is_none()) { self.cell_sel = None; }
        self.fix_selection();
        true
    }
}
