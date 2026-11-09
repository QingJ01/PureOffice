//! Helpers shared by the legacy-format readers (RTF, Word 97 .doc, ODT).

use crate::model::*;

/// A table block from rows of cell text (a cell's `\n` separates paragraphs).
pub fn table_block(rows: Vec<Vec<String>>) -> Block {
    let ncols = rows.iter().map(|r| r.len()).max().unwrap_or(1).max(1);
    let rows: Vec<Vec<TableCell>> = rows
        .into_iter()
        .map(|r| {
            let mut cells: Vec<TableCell> = r
                .into_iter()
                .map(|t| {
                    let mut c = TableCell::empty();
                    c.blocks = t.split('\n').map(Block::text).collect();
                    c
                })
                .collect();
            cells.resize_with(ncols, TableCell::empty);
            cells
        })
        .collect();
    let mut t = Table { col_widths: vec![Table::DEFAULT_WIDTH; ncols], header_rows: 0, header_col: false, rows };
    t.repair();
    Block::new(BlockKind::Table(t), RichText::default())
}
