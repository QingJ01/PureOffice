//! The rows of a sheet, by position: chunks of consecutive rows, allocated as
//! they are needed.

use std::borrow::Cow;

use bitcode::{Decode, Encode};

use super::changes::{Changes, Was};
use super::row::Row;
use super::stamp::Stamp;
use crate::constants::LAST_ROW;
use crate::types::{ArrayKind, Cell, FormulaValue, SpillValue};

const CHUNK_BITS: u32 = 10;
const CHUNK_ROWS: usize = 1 << CHUNK_BITS;
const CHUNK_MASK: usize = CHUNK_ROWS - 1;

/// The cells of a worksheet, by row and column. Both are 1-indexed.
///
/// A row can exist without cells: `set_row` with no cells creates one. The xlsx
/// importer does that for rows that carry a height or a style and nothing
/// else, and the exporter writes a `<row>` element for every row that exists
/// here, so such rows survive a round trip. Removing the last cell of a row
/// with `remove_cell` removes the row.
///
/// Rows outside the sheet, below 1 or beyond the last row, cannot hold cells:
/// writing to them does nothing and reading them finds nothing.
#[derive(Encode, Decode, Debug, Clone, Default)]
pub struct SheetData {
    /// `chunks[i]` holds rows `i * CHUNK_ROWS ..`, if any of them exists.
    chunks: Vec<Option<Box<Chunk>>>,
    /// How many rows exist.
    row_count: usize,
    /// pureoffice: what changed since the last evaluation. Not saved.
    #[bitcode(skip)]
    changes: Changes,
}

#[derive(Encode, Decode, Debug, Clone)]
pub(crate) struct Chunk {
    /// Always `CHUNK_ROWS` long.
    rows: Vec<Option<Row>>,
    /// How many of them exist. A chunk with none is freed.
    used: usize,
    /// pureoffice: says which content this is. Not saved.
    #[bitcode(skip)]
    stamp: Stamp,
}

impl Chunk {
    fn new() -> Self {
        let mut rows = Vec::new();
        rows.resize_with(CHUNK_ROWS, || None);
        Chunk {
            rows,
            used: 0,
            stamp: Stamp::default(),
        }
    }
}

/// pureoffice: whether two cells are the same down to the sign of a zero.
fn is_identical(a: &Option<Cell>, b: &Option<Cell>) -> bool {
    let number = |cell: &Option<Cell>| match cell {
        Some(
            Cell::NumberCell { v, .. }
            | Cell::CellFormula {
                v: FormulaValue::Number(v),
                ..
            }
            | Cell::ArrayFormula {
                v: FormulaValue::Number(v),
                ..
            }
            | Cell::SpillCell {
                v: SpillValue::Number(v),
                ..
            },
        ) => Some(v.to_bits()),
        _ => None,
    };
    number(a) == number(b) && a == b
}

/// The chunk and the place in it of a row, if the row is within the sheet.
#[inline]
fn locate(row: i32) -> Option<(usize, usize)> {
    if !(1..=LAST_ROW).contains(&row) {
        return None;
    }
    let row = row as usize;
    Some((row >> CHUNK_BITS, row & CHUNK_MASK))
}

impl SheetData {
    pub fn new() -> Self {
        Self::default()
    }

    #[inline]
    pub(super) fn row(&self, row: i32) -> Option<&Row> {
        let (chunk, index) = locate(row)?;
        self.chunks.get(chunk)?.as_ref()?.rows[index].as_ref()
    }

    #[inline]
    fn row_mut(&mut self, row: i32) -> Option<&mut Row> {
        let (chunk, index) = locate(row)?;
        let chunk = self.chunks.get_mut(chunk)?.as_mut()?;
        chunk.stamp.forget();
        chunk.rows[index].as_mut()
    }

    /// The row, created if it does not exist. `None` outside the sheet.
    fn row_or_insert(&mut self, row: i32) -> Option<&mut Row> {
        let (chunk, index) = locate(row)?;
        if chunk >= self.chunks.len() {
            self.chunks.resize_with(chunk + 1, || None);
        }
        let chunk = self.chunks[chunk].get_or_insert_with(|| Box::new(Chunk::new()));
        chunk.stamp.forget();
        if chunk.rows[index].is_none() {
            chunk.rows[index] = Some(Row::default());
            chunk.used += 1;
            self.row_count += 1;
        }
        chunk.rows[index].as_mut()
    }

    /// Every row that exists with its number, in ascending order.
    fn rows_in_order(&self) -> impl Iterator<Item = (i32, &Row)> {
        self.chunks
            .iter()
            .enumerate()
            .filter_map(|(chunk_index, chunk)| Some((chunk_index, chunk.as_ref()?)))
            .flat_map(|(chunk_index, chunk)| {
                chunk
                    .rows
                    .iter()
                    .enumerate()
                    .filter_map(move |(index, row)| {
                        let number = (chunk_index << CHUNK_BITS) | index;
                        Some((number as i32, row.as_ref()?))
                    })
            })
    }

    /// The cell at a position, if there is one.
    #[inline]
    pub fn cell(&self, row: i32, column: i32) -> Option<Cow<'_, Cell>> {
        self.row(row)?.get(column)
    }

    /// The cell at a position, to be changed in place.
    pub fn cell_mut(&mut self, row: i32, column: i32) -> Option<&mut Cell> {
        self.note_change(row, column);
        self.row_mut(row)?.get_mut(column)
    }

    /// Puts a cell at a position and returns the one that was there.
    pub fn set_cell(&mut self, row: i32, column: i32, cell: Cell) -> Option<Cell> {
        self.note_change(row, column);
        self.row_or_insert(row)?.insert(column, cell)
    }

    /// Removes the cell at a position and returns it.
    pub fn remove_cell(&mut self, row: i32, column: i32) -> Option<Cell> {
        self.note_change(row, column);
        let row_data = self.row_mut(row)?;
        let cell = row_data.remove(column)?;
        if row_data.is_empty() {
            self.remove_row(row);
        }
        Some(cell)
    }

    /// True if the sheet has no rows.
    pub fn is_empty(&self) -> bool {
        self.row_count == 0
    }

    /// Every cell of the sheet with its row and column, in natural order:
    /// by row, and within a row by column.
    pub fn cells(&self) -> impl Iterator<Item = (i32, i32, Cow<'_, Cell>)> {
        self.rows_in_order().flat_map(|(row, row_data)| {
            row_data
                .iter()
                .map(move |(column, cell)| (row, column, cell))
        })
    }

    /// The rows that exist, in ascending order.
    pub fn rows(&self) -> Vec<i32> {
        self.rows_in_order().map(|(row, _)| row).collect()
    }

    /// The columns of a row that have cells, in ascending order.
    pub fn columns_in_row(&self, row: i32) -> Vec<i32> {
        match self.row(row) {
            Some(row_data) => row_data.iter().map(|(column, _)| column).collect(),
            None => Vec::new(),
        }
    }

    /// The cells of a row with their column, in ascending order of column.
    pub fn cells_in_row(&self, row: i32) -> Vec<(i32, Cow<'_, Cell>)> {
        match self.row(row) {
            Some(row_data) => row_data.iter().collect(),
            None => Vec::new(),
        }
    }

    /// The cells of a row from `first_column` to `last_column`, both included,
    /// with their column, in ascending order of column. Reading a stretch of a
    /// row this way finds the row once, not once per cell.
    pub fn cells_in_row_between(
        &self,
        row: i32,
        first_column: i32,
        last_column: i32,
    ) -> impl Iterator<Item = (i32, Cow<'_, Cell>)> {
        self.row(row)
            .map(|row_data| row_data.iter_from(first_column))
            .into_iter()
            .flatten()
            .take_while(move |(column, _)| *column <= last_column)
    }

    /// The numbers of a row from `first_column` to `last_column`, both
    /// included, if the row holds them as numbers and nothing else, with none
    /// missing. `None` is no news about the row: its cells say what it holds.
    #[inline]
    pub fn numbers_in_row_between(
        &self,
        row: i32,
        first_column: i32,
        last_column: i32,
    ) -> Option<&[f64]> {
        match self.row(row)? {
            Row::Numbers {
                first_column: row_first_column,
                values,
                ..
            } => {
                let first = Row::offset(*row_first_column, values, first_column)?;
                let last = Row::offset(*row_first_column, values, last_column)?;
                values.get(first..=last)
            }
            Row::Cells(_) => None,
        }
    }

    /// pureoffice: the formula cells, in natural order: row, column, index of
    /// the formula, and whether it is the anchor of an array with other cells.
    pub(crate) fn formulas(&self) -> impl Iterator<Item = (i32, i32, i32, bool)> + '_ {
        self.rows_in_order()
            .filter_map(|(row, row_data)| match row_data {
                Row::Cells(cells) => Some((row, cells)),
                Row::Numbers { .. } => None,
            })
            .flat_map(|(row, cells)| {
                cells.iter().filter_map(move |(column, cell)| match cell {
                    Cell::CellFormula { f, .. } => Some((row, *column, *f, false)),
                    Cell::ArrayFormula { f, r, kind, .. } => {
                        let is_single = *r == (1, 1) && matches!(kind, ArrayKind::Dynamic);
                        Some((row, *column, *f, !is_single))
                    }
                    _ => None,
                })
            })
    }

    /// pureoffice: what is at a position, as far as the evaluation cares.
    pub(crate) fn what_is_at(&self, row: i32, column: i32) -> Was {
        match self.cell(row, column).as_deref() {
            None => Was::Absent,
            Some(Cell::CellFormula { f, .. }) => Was::Formula(*f),
            Some(Cell::ArrayFormula {
                f,
                r: (1, 1),
                kind: ArrayKind::Dynamic,
                ..
            }) => Was::Single(*f),
            Some(Cell::ArrayFormula { .. } | Cell::SpillCell { .. }) => Was::Array,
            Some(_) => Was::Constant,
        }
    }

    /// pureoffice: whether there is a formula at a position that was evaluated.
    pub(crate) fn has_result(&self, row: i32, column: i32) -> bool {
        match self.cell(row, column).as_deref() {
            Some(Cell::CellFormula { v, .. } | Cell::ArrayFormula { v, .. }) => {
                !matches!(v, FormulaValue::Unevaluated)
            }
            _ => false,
        }
    }

    /// pureoffice: the cell at a position is about to change.
    #[inline]
    fn note_change(&mut self, row: i32, column: i32) {
        if self.changes.wanted(row, column) {
            let was = self.what_is_at(row, column);
            self.changes.push(row, column, was);
        }
    }

    fn note_row_change(&mut self, row: i32) {
        if self.changes.since().is_some() {
            for column in self.columns_in_row(row) {
                self.note_change(row, column);
            }
        }
    }

    /// pureoffice: starts the list of changes over: the sheet holds the results
    /// of the evaluation `since`. With `None` no list is kept. Returns the
    /// list until now.
    pub(crate) fn follow_changes(&mut self, since: Option<u64>) -> Changes {
        std::mem::replace(&mut self.changes, Changes::new(since))
    }

    /// pureoffice: the evaluation the list of changes starts from, if there is
    /// a list.
    pub(crate) fn changes_since(&self) -> Option<u64> {
        self.changes.since()
    }

    /// pureoffice: what the chunks of rows are, one after the other: two with
    /// the same stamp are the same. `None` for one without rows.
    pub(crate) fn chunk_stamps(&self) -> Vec<Option<u64>> {
        self.chunks.iter().map(|chunk| Some(chunk.as_ref()?.stamp.get())).collect()
    }

    /// pureoffice: what the cells are, for `Worksheet::content_version`.
    pub(crate) fn hash_stamps(&self, hasher: &mut impl std::hash::Hasher) {
        hasher.write_usize(self.chunks.len());
        for chunk in &self.chunks {
            hasher.write_u64(chunk.as_ref().map_or(0, |chunk| chunk.stamp.get()));
        }
    }

    /// pureoffice: a chunk of rows, to be saved.
    pub(crate) fn chunk(&self, index: usize) -> Option<&Chunk> {
        self.chunks.get(index)?.as_deref()
    }

    /// pureoffice: the chunks as they were saved, with their stamps.
    pub(crate) fn from_chunks(chunks: Vec<Option<(u64, Chunk)>>) -> Self {
        let chunks: Vec<Option<Box<Chunk>>> = chunks
            .into_iter()
            .map(|chunk| {
                let (stamp, mut chunk) = chunk?;
                chunk.stamp.set(stamp);
                Some(Box::new(chunk))
            })
            .collect();
        SheetData {
            row_count: chunks.iter().flatten().map(|chunk| chunk.used).sum(),
            chunks,
            changes: Changes::default(),
        }
    }

    /// pureoffice: puts chunks back that were saved, in place of those there
    /// are now, and leaves the sheet with `count` of them. The cells that are
    /// other ones then are changes, like any other. Returns them.
    pub(crate) fn restore_chunks(
        &mut self,
        count: usize,
        chunks: Vec<(usize, Option<(u64, Chunk)>)>,
    ) -> Vec<(i32, i32)> {
        let mut changed = Vec::new();
        self.chunks.resize_with(count.max(self.chunks.len()), || None);
        for (index, saved) in chunks {
            let from = changed.len();
            let before = self.chunks[index].as_deref().map(|chunk| &chunk.rows);
            let after = saved.as_ref().map(|(_, chunk)| &chunk.rows);
            for place in 0..CHUNK_ROWS {
                let row = |rows: Option<&Vec<Option<Row>>>| rows?[place].clone();
                let (before, after) = (row(before), row(after));
                let columns = |row: &Option<Row>| -> Vec<i32> {
                    row.iter().flat_map(Row::iter).map(|(column, _)| column).collect()
                };
                let mut all = columns(&before);
                all.extend(columns(&after));
                all.sort_unstable();
                all.dedup();
                let cell = |row: &Option<Row>, column: i32| {
                    row.as_ref().and_then(|row| row.get(column).map(Cow::into_owned))
                };
                all.retain(|column| {
                    !is_identical(&cell(&before, *column), &cell(&after, *column))
                });
                let number = ((index << CHUNK_BITS) | place) as i32;
                changed.extend(all.into_iter().map(|column| (number, column)));
            }
            for (row, column) in &changed[from..] {
                self.note_change(*row, *column);
            }
            self.chunks[index] = saved.map(|(stamp, mut chunk)| {
                chunk.stamp.set(stamp);
                Box::new(chunk)
            });
        }
        self.chunks.truncate(count);
        self.row_count = self.chunks.iter().flatten().map(|chunk| chunk.used).sum();
        changed
    }

    /// Removes every cell of a row, and the row.
    pub fn remove_row(&mut self, row: i32) {
        self.note_row_change(row);
        let Some((chunk_index, index)) = locate(row) else {
            return;
        };
        let Some(Some(chunk)) = self.chunks.get_mut(chunk_index) else {
            return;
        };
        if chunk.rows[index].take().is_some() {
            chunk.stamp.forget();
            chunk.used -= 1;
            self.row_count -= 1;
            if chunk.used == 0 {
                self.chunks[chunk_index] = None;
            }
        }
    }

    /// Replaces the cells of a row. The row exists afterwards, even with no
    /// cells. If a column is given twice the last one stays.
    pub fn set_row(&mut self, row: i32, cells: impl IntoIterator<Item = (i32, Cell)>) {
        // Collected at its exact size: a row grown cell by cell from empty
        // starts with room for four, and a sheet with a million short rows
        // paid for that four times over.
        let mut cells: Vec<(i32, Cell)> = cells.into_iter().collect();
        // A file gives the cells of a row from left to right, and then there
        // is nothing to sort and no column given twice.
        if !cells.is_sorted_by(|earlier, later| earlier.0 < later.0) {
            cells.sort_by_key(|(column, _)| *column);
            // Of two cells in the same column the later one stays: it is moved
            // into the slot of the earlier one, which `dedup_by` then keeps.
            cells.dedup_by(|later, earlier| {
                if later.0 == earlier.0 {
                    std::mem::swap(&mut later.1, &mut earlier.1);
                    true
                } else {
                    false
                }
            });
        }
        cells.shrink_to_fit();
        self.note_row_change(row);
        if self.changes.since().is_some() {
            for (column, _) in &cells {
                self.note_change(row, *column);
            }
        }
        if let Some(row_data) = self.row_or_insert(row) {
            *row_data = Row::from_cells(cells);
        }
    }
}

/// Two sheets are equal when they have the same rows and the same cells.
/// Which chunks happen to be allocated is not part of that.
impl PartialEq for SheetData {
    fn eq(&self, other: &Self) -> bool {
        self.row_count == other.row_count && self.rows_in_order().eq(other.rows_in_order())
    }
}
