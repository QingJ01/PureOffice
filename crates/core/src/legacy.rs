//! Helpers shared by the legacy-format readers (RTF, Word 97 .doc, ODT).

use crate::model::*;

/// A table block from rows of cell text (a cell's `\n` separates paragraphs).
pub fn table_block(rows: Vec<Vec<String>>) -> Block {
    cells_table_block(rows.iter().map(|r| r.iter().map(|t| t.split('\n').map(Block::text).collect()).collect()).collect())
}

/// A table block from the blocks of its cells.
pub(crate) fn cells_table_block(rows: Vec<Vec<Vec<Block>>>) -> Block {
    let ncols = rows.iter().map(|r| r.len()).max().unwrap_or(1).max(1);
    let rows: Vec<Vec<TableCell>> = rows
        .into_iter()
        .map(|r| {
            let mut cells: Vec<TableCell> = r
                .into_iter()
                .map(|blocks| if blocks.is_empty() { TableCell::empty() } else { TableCell { blocks, ..TableCell::empty() } })
                .collect();
            cells.resize_with(ncols, TableCell::empty);
            cells
        })
        .collect();
    let mut t = Table { column_grid: None, column_revisions: vec![None; ncols], col_widths: vec![Table::DEFAULT_WIDTH; ncols], col_aligns: vec![], header_rows: 0, header_col: false, row_revisions: vec![None; rows.len()], rows };
    t.repair();
    Block::new(BlockKind::Table(t), RichText::default())
}
