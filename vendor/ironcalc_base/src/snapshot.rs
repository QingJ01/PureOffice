//! pureoffice: a copy of the workbook that shares with an earlier one what did
//! not change since.
//!
//! A history that keeps `to_bytes()` after every edit writes the whole workbook
//! for each cell typed. Here the workbook is saved in parts: every chunk of
//! rows (`sheet_data`), every block of strings and every other field is one.
//! A part that is the same as in the snapshot before is that part, not another
//! one like it. For the cells the stamp of the chunk says so without looking
//! at them, and the texts of the workbook are only ever added to; the rest is
//! little, and is saved and compared.
//!
//! What a snapshot holds is what `to_bytes()` writes: the parts are encoded the
//! same way, but for tables and links, which are sorted. Two snapshots are
//! equal if and only if their workbooks are.

use std::collections::HashMap;
use std::sync::Arc;

use bitcode::{decode, encode, DecodeOwned, Encode};

use crate::evaluation::CellState;
use crate::model::Model;
use crate::sheet_data::chunks::Chunk;
use crate::sheet_data::stamp::unique;
use crate::types::{Workbook, Worksheet};
use crate::UserModel;

/// Strings and formulas per part.
const BLOCK: usize = 1024;

type Part = Arc<[u8]>;

/// Encoded, or the part there is if that is the same.
fn part<T: Encode + ?Sized>(value: &T, before: Option<&Part>) -> Part {
    let bytes = encode(value);
    match before {
        Some(part) if **part == *bytes => Arc::clone(part),
        _ => bytes.into(),
    }
}

fn read<T: DecodeOwned>(part: &Part) -> Result<T, String> {
    decode(part).map_err(|error| format!("Error parsing workbook: {error}"))
}

/// In the order of the keys: a map has them in one that is different in
/// every copy.
fn sorted<K: Clone + Ord, V: Clone>(map: &HashMap<K, V>) -> Vec<(K, V)> {
    let mut entries: Vec<_> = map.iter().map(|(key, v)| (key.clone(), v.clone())).collect();
    entries.sort_by(|a, b| a.0.cmp(&b.0));
    entries
}

fn blocks(strings: &[String], unchanged: usize, before: &[Part]) -> Vec<Part> {
    let known = unchanged / BLOCK;
    let rest = strings.chunks(BLOCK).enumerate().skip(known);
    let rest = rest.map(|(index, block)| part(block, before.get(index)));
    before[..known].iter().cloned().chain(rest).collect()
}

fn strings(blocks: &[Part]) -> Result<Vec<String>, String> {
    let mut strings = Vec::with_capacity(blocks.len() * BLOCK);
    for block in blocks {
        strings.append(&mut read(block)?);
    }
    Ok(strings)
}

/// One chunk of rows, if there is any in it.
#[derive(Clone)]
struct Cells {
    stamp: u64,
    rows: Part,
}

#[derive(Clone)]
struct Sheet {
    id: u32,
    fields: Vec<Part>,
    formulas: Vec<Part>,
    cells: Vec<Option<Cells>>,
}

/// See the head of this file.
#[derive(Clone)]
pub struct Snapshot {
    /// Which model it is of, and how many strings that had. The first of them
    /// are the same as long as it lives.
    lineage: u64,
    string_count: usize,
    fields: Vec<Part>,
    strings: Vec<Part>,
    sheets: Vec<Sheet>,
}

impl Sheet {
    fn new(worksheet: &Worksheet, before: Option<&Sheet>) -> Sheet {
        // By name, so that a new field is not forgotten here.
        let Worksheet {
            dimension,
            cols,
            rows,
            name,
            sheet_data,
            shared_formulas,
            sheet_id,
            state,
            color,
            merged_cells,
            comments,
            frozen_rows,
            frozen_columns,
            show_grid_lines,
            conditional_formatting,
            links,
        } = worksheet;
        let field = |index: usize| before.map(|sheet| &sheet.fields[index]);
        let cells = |index: usize| before?.cells.get(index)?.as_ref();
        Sheet {
            id: *sheet_id,
            fields: vec![
                part(&(dimension.as_str(), name.as_str(), *sheet_id), field(0)),
                part(&(*frozen_rows, *frozen_columns, *show_grid_lines), field(1)),
                part(state, field(2)),
                part(color, field(3)),
                part(cols, field(4)),
                part(rows, field(5)),
                part(merged_cells, field(6)),
                part(comments, field(7)),
                part(conditional_formatting, field(8)),
                part(&sorted(links), field(9)),
            ],
            formulas: blocks(shared_formulas, 0, before.map_or(&[], |sheet| &sheet.formulas)),
            cells: (sheet_data.chunk_stamps().into_iter().enumerate())
                .map(|(index, stamp)| {
                    let before = cells(index);
                    Some(match (stamp?, before) {
                        (stamp, Some(before)) if before.stamp == stamp => before.clone(),
                        (stamp, before) => Cells {
                            stamp,
                            rows: part(
                                sheet_data.chunk(index)?,
                                before.map(|before| &before.rows),
                            ),
                        },
                    })
                })
                .collect(),
        }
    }

    fn read(&self) -> Result<Worksheet, String> {
        let fields = &self.fields;
        let (dimension, name, sheet_id) = read(&fields[0])?;
        let (frozen_rows, frozen_columns, show_grid_lines) = read(&fields[1])?;
        let chunks = (0..self.cells.len()).map(|index| self.chunk(index)).collect::<Result<_, _>>()?;
        Ok(Worksheet {
            dimension,
            cols: read(&fields[4])?,
            rows: read(&fields[5])?,
            name,
            sheet_data: crate::types::SheetData::from_chunks(chunks),
            shared_formulas: strings(&self.formulas)?,
            sheet_id,
            state: read(&fields[2])?,
            color: read(&fields[3])?,
            merged_cells: read(&fields[6])?,
            comments: read(&fields[7])?,
            frozen_rows,
            frozen_columns,
            show_grid_lines,
            conditional_formatting: read(&fields[8])?,
            links: read::<Vec<_>>(&fields[9])?.into_iter().collect(),
        })
    }

    fn chunk(&self, index: usize) -> Result<Option<(u64, Chunk)>, String> {
        match self.cells.get(index) {
            Some(Some(cells)) => Ok(Some((cells.stamp, read(&cells.rows)?))),
            _ => Ok(None),
        }
    }

    fn parts(&self) -> impl Iterator<Item = &Part> {
        let cells = self.cells.iter().flatten().map(|cells| &cells.rows);
        self.fields.iter().chain(&self.formulas).chain(cells)
    }
}

impl Snapshot {
    /// The workbook as it is now. It shares what it can with `before`, which
    /// may be of any workbook; the more they have in common the better.
    pub fn new(model: &UserModel, before: Option<&Snapshot>) -> Snapshot {
        Snapshot::of(&model.model, before)
    }

    fn of(model: &Model, before: Option<&Snapshot>) -> Snapshot {
        let Workbook {
            shared_strings,
            defined_names,
            worksheets,
            styles,
            name,
            settings,
            metadata,
            tables,
            theme,
        } = &model.workbook;
        let lineage = model.evaluation.lineage;
        let unchanged = match before {
            Some(before) if before.lineage == lineage => {
                before.string_count.min(shared_strings.len())
            }
            _ => 0,
        };
        let field = |index: usize| before.map(|before| &before.fields[index]);
        let sheet = |id: u32| before?.sheets.iter().find(|sheet| sheet.id == id);
        Snapshot {
            lineage,
            string_count: shared_strings.len(),
            fields: vec![
                part(defined_names, field(0)),
                part(styles, field(1)),
                part(name, field(2)),
                part(settings, field(3)),
                part(metadata, field(4)),
                part(&sorted(tables), field(5)),
                part(theme, field(6)),
            ],
            strings: blocks(shared_strings, unchanged, before.map_or(&[], |before| &before.strings)),
            sheets: (worksheets.iter())
                .map(|worksheet| Sheet::new(worksheet, sheet(worksheet.sheet_id)))
                .collect(),
        }
    }

    /// The workbook it was made of, with the results that were in the cells.
    pub fn restore<'a>(&self, language_id: &'a str) -> Result<UserModel<'a>, String> {
        let fields = &self.fields;
        let workbook = Workbook {
            shared_strings: strings(&self.strings)?,
            defined_names: read(&fields[0])?,
            worksheets: self.sheets.iter().map(Sheet::read).collect::<Result<_, _>>()?,
            styles: read(&fields[1])?,
            name: read(&fields[2])?,
            settings: read(&fields[3])?,
            metadata: read(&fields[4])?,
            tables: read::<Vec<_>>(&fields[5])?.into_iter().collect(),
            theme: read(&fields[6])?,
        };
        Ok(UserModel::from_model(Model::from_workbook(workbook, language_id)?))
    }

    /// The same for a model that has the results of its formulas, and differs
    /// from the snapshot in cells only: those are put back, and the formulas,
    /// what is known about them and every other cell stay. `false`, and
    /// nothing changed, if it is not like that.
    pub(crate) fn restore_cells(&self, model: &mut Model) -> Result<bool, String> {
        if model.evaluation.results.is_none() || model.computed_ranges.is_some() {
            return Ok(false);
        }
        let now = Snapshot::of(model, Some(self));
        // A part that is the same is the same part.
        let same = |a: &[Part], b: &[Part]| {
            a.len() == b.len() && a.iter().zip(b).all(|(a, b)| Arc::ptr_eq(a, b))
        };
        let sheets = || now.sheets.iter().zip(&self.sheets);
        if !same(&now.fields, &self.fields)
            || now.sheets.len() != self.sheets.len()
            || !sheets().all(|(now, then)| {
                same(&now.fields, &then.fields) && same(&now.formulas, &then.formulas)
            })
        {
            return Ok(false);
        }
        // Everything is read before anything is written.
        let mut chunks = Vec::with_capacity(self.sheets.len());
        for (now, then) in sheets() {
            let mut changed = Vec::new();
            for index in 0..now.cells.len().max(then.cells.len()) {
                let rows = |sheet: &Sheet| sheet.cells.get(index)?.as_ref().map(|c| c.rows.clone());
                let same = match (rows(now), rows(then)) {
                    (Some(now), Some(then)) => Arc::ptr_eq(&now, &then),
                    (None, None) => true,
                    _ => false,
                };
                if !same {
                    changed.push((index, then.chunk(index)?));
                }
            }
            chunks.push(changed);
        }
        if !same(&now.strings, &self.strings) {
            let strings = strings(&self.strings)?;
            model.shared_strings =
                strings.iter().enumerate().map(|(index, s)| (s.clone(), index)).collect();
            model.workbook.shared_strings = strings;
            // It is another list than the one the snapshots so far know.
            model.evaluation.lineage = unique();
        }
        for (index, changed) in chunks.into_iter().enumerate() {
            let sheet_data = &mut model.workbook.worksheets[index].sheet_data;
            for (row, column) in
                sheet_data.restore_chunks(self.sheets[index].cells.len(), changed)
            {
                let key = (index as u32, row, column);
                // The link of a formula that may be gone. If it is not, it
                // makes one when it runs.
                model.links.remove(&key);
                // The results came with the cells.
                model.evaluation.cells.remove(&key);
                if sheet_data.has_result(row, column) {
                    model.evaluation.cells.insert(key, CellState::Evaluated);
                }
            }
        }
        model.evaluate_conditional_formatting();
        Ok(true)
    }

    fn parts(&self) -> impl Iterator<Item = &Part> {
        let sheets = self.sheets.iter().flat_map(Sheet::parts);
        self.fields.iter().chain(&self.strings).chain(sheets)
    }

    /// How many bytes its parts have, without those `before` has as well.
    pub fn size(&self, before: Option<&Snapshot>) -> usize {
        let known: std::collections::HashSet<*const u8> =
            before.into_iter().flat_map(Snapshot::parts).map(|part| part.as_ptr()).collect();
        self.parts().filter(|part| !known.contains(&part.as_ptr())).map(|part| part.len()).sum()
    }
}

impl PartialEq for Snapshot {
    fn eq(&self, other: &Self) -> bool {
        // Where a sheet has no rows is a part, too: `cells`.
        let shape = |snapshot: &Snapshot| -> Vec<(usize, Vec<bool>)> {
            (snapshot.sheets.iter())
                .map(|sheet| {
                    let cells = sheet.cells.iter().map(Option::is_some).collect();
                    (sheet.formulas.len(), cells)
                })
                .collect()
        };
        self.strings.len() == other.strings.len()
            && shape(self) == shape(other)
            && self.parts().zip(other.parts()).all(|(a, b)| Arc::ptr_eq(a, b) || a == b)
    }
}
