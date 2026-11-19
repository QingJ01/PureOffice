//! Helpers shared by the legacy-format readers (RTF, Word 97 .doc, ODT).

use crate::model::*;

/// A table block from rows of cell text (a cell's `\n` separates paragraphs).
pub fn table_block(rows: Vec<Vec<String>>) -> Block {
    rich_table_block(rows.into_iter().map(|r|r.into_iter().map(RichText::plain).collect()).collect())
}

pub(crate) fn rich_table_block(rows: Vec<Vec<RichText>>) -> Block {
    let ncols = rows.iter().map(|r| r.len()).max().unwrap_or(1).max(1);
    let rows: Vec<Vec<TableCell>> = rows
        .into_iter()
        .map(|r| {
            let mut cells: Vec<TableCell> = r
                .into_iter()
                .map(|t| {
                    let mut c = TableCell::empty();
                    let mut start=0;
                    c.blocks=t.text.split('\n').map(|line| {
                        let part=t.slice(start..start+line.len());start+=line.len()+1;
                        Block::new(BlockKind::Text,part)
                    }).collect();
                    c
                })
                .collect();
            cells.resize_with(ncols, TableCell::empty);
            cells
        })
        .collect();
    let mut t = Table { column_grid: None, column_revisions: vec![None; ncols], col_widths: vec![Table::DEFAULT_WIDTH; ncols], col_aligns: vec![], header_rows: 0, header_col: false, row_revisions: vec![None; rows.len()], rows };
    t.repair();
    Block::new(BlockKind::Table(t), RichText::default())
}
