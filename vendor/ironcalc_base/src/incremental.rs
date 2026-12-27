//! pureoffice: evaluating what an edit can have changed, and nothing else.
//!
//! After an evaluation every formula holds its result, and the sheets keep a
//! list of the cells written from then on (`sheet_data/changes.rs`). The next
//! `evaluate()` asks `Dependencies` which formulas depend on those, forgets
//! that they were evaluated and evaluates them; the others give the result they
//! hold. That is the end of a pass like any other (`evaluation.rs`), and it
//! leaves what a pass over everything would have left.
//!
//! It is only done where that is certain. Everything is evaluated instead
//! (`Model::evaluate_all`):
//!
//! * the first time, and after `evaluate_pending`;
//! * when something else than cells changed: sheets, their names or order,
//!   defined names, tables, the locale, the time zone or the language, or a
//!   whole row or column was inserted, deleted or moved;
//! * when an array of more than one cell is involved: the edit wrote to one, a
//!   formula that has to run has one or gets one, an array finds no room for
//!   its cells, or cells were merged while there are arrays. Where they spill
//!   depends on the order of a pass;
//! * when an array of a fixed area made its cells in the last evaluation, after
//!   other formulas may have read them;
//! * when there is a circular reference, before the edit or because of it;
//! * while `watch_computed_ranges` notes what the formulas ask for;
//! * when so many formulas are affected that going through all of them is not
//!   slower.
//!
//! The dependencies are worked out at the first edit, not when a workbook is
//! opened, and follow the edits from then on.

use std::sync::Arc;

use crate::dependencies::{Affected, Dependencies, Segment};
use crate::evaluation::{key, CellKey, KeyBuild};
use crate::expressions::parser::Node;
use crate::expressions::token::Error;
use crate::expressions::types::CellReferenceIndex;
use crate::model::Model;
use crate::sheet_data::changes::Was;
use crate::sheet_data::stamp::unique;
use crate::types::{Cell, FormulaValue, MergedCell, Table};
use std::collections::{HashMap, HashSet};

/// The state of the workbook that the results in its cells belong to.
pub(crate) struct Results {
    /// The lists of changes start from this evaluation.
    evaluation: u64,
    sheets: Vec<SheetState>,
    tables: HashMap<String, Table>,
    timezone: String,
    /// Where they are: there is one of each.
    locale: usize,
    language: usize,
    /// The last used row and column of the sheets, where they are known.
    used_area: HashMap<u32, (i32, i32)>,
    dependencies: Option<Box<Dependencies>>,
}

fn address<T>(of: &T) -> usize {
    std::ptr::from_ref(of) as usize
}

struct SheetState {
    name: String,
    /// Reading the formulas again makes new ones. This one is held on to, so
    /// that no new one can take its place in memory.
    formula: Option<Arc<Node>>,
    /// Only while there are arrays.
    merged_cells: Vec<MergedCell>,
}

/// Fewer formulas than this are evaluated one by one however many others there
/// are.
const FEW: usize = 1000;

impl<'a> Model<'a> {
    /// Forgets which formulas have their result: the next `evaluate()`
    /// evaluates all of them. For changes that are not changes of cells.
    pub(crate) fn forget_results(&mut self) {
        self.evaluation.results = None;
    }

    /// After a complete evaluation: from now on changes are listed.
    pub(crate) fn remember_results(&mut self, mut dependencies: Option<Box<Dependencies>>) {
        let arrays = !self.evaluation.anchor_order.is_empty();
        let used_area = std::mem::take(&mut self.evaluation.used_area);
        self.evaluation.results = None;
        // A loop, or an array without room, may dissolve by an edit that no
        // formula on it reads.
        if !self.evaluation.circular.is_empty()
            || self.evaluation.made_cells
            || (arrays && self.has_blocked_array())
        {
            return;
        }
        if let Some(dependencies) = &mut dependencies {
            for anchor in &self.evaluation.anchor_order {
                if let Some(Cell::ArrayFormula { f, r, .. }) = self.fetch_cell(*anchor).as_deref() {
                    if *r != (1, 1) {
                        dependencies.note_array(anchor.sheet, anchor.column, *f);
                    }
                }
            }
        }
        let evaluation = unique();
        let mut sheets = Vec::with_capacity(self.workbook.worksheets.len());
        for (index, worksheet) in self.workbook.worksheets.iter_mut().enumerate() {
            worksheet.sheet_data.follow_changes(Some(evaluation));
            let formulas = self.parsed_formulas.get(index);
            sheets.push(SheetState {
                name: worksheet.name.clone(),
                formula: formulas.and_then(|f| f.first()).map(|(node, _)| Arc::clone(node)),
                merged_cells: if arrays {
                    worksheet.merged_cells.clone()
                } else {
                    Vec::new()
                },
            });
        }
        self.evaluation.results = Some(Results {
            evaluation,
            sheets,
            tables: self.workbook.tables.clone(),
            timezone: self.workbook.settings.tz.clone(),
            locale: address(self.locale),
            language: address(self.language),
            used_area,
            dependencies,
        });
    }

    fn has_blocked_array(&self) -> bool {
        self.evaluation.anchor_order.iter().any(|anchor| self.is_blocked_array(*anchor))
    }

    /// The anchor of an array that finds no room.
    pub(crate) fn is_blocked_array(&self, anchor: CellReferenceIndex) -> bool {
        matches!(
            self.fetch_cell(anchor).as_deref(),
            Some(Cell::ArrayFormula {
                v: FormulaValue::Error {
                    ei: Error::SPILL,
                    ..
                },
                ..
            })
        )
    }

    /// Whether the workbook is, but for its cells, the one the results are of.
    fn is_the_workbook_of(&self, results: &Results) -> bool {
        let arrays = !self.evaluation.anchor_order.is_empty();
        self.computed_ranges.is_none()
            && results.locale == address(self.locale)
            && results.language == address(self.language)
            && results.timezone == self.workbook.settings.tz
            && results.sheets.len() == self.workbook.worksheets.len()
            && results.sheets.len() == self.parsed_formulas.len()
            && (results.sheets.iter())
                .zip(&self.workbook.worksheets)
                .zip(&self.parsed_formulas)
                .all(|((state, worksheet), formulas)| {
                    worksheet.sheet_data.changes_since() == Some(results.evaluation)
                        && state.name == worksheet.name
                        && match (&state.formula, formulas.first()) {
                            (Some(before), Some((now, _))) => Arc::ptr_eq(before, now),
                            (before, _) => before.is_none(),
                        }
                        && (!arrays || state.merged_cells == worksheet.merged_cells)
                })
            && results.tables == self.workbook.tables
    }

    /// Evaluates the formulas the changes since the last evaluation can have
    /// an effect on. Says so if it did not, and everything has to be evaluated,
    /// and gives the dependencies if they are up to date all the same.
    pub(crate) fn evaluate_changes(&mut self) -> Result<(), Option<Box<Dependencies>>> {
        let mut results = self.evaluation.results.take().ok_or(None)?;
        if !self.is_the_workbook_of(&results) {
            return Err(None);
        }

        // By column and from top to bottom: neighbours become one segment.
        let mut changes: Vec<(u32, i32, i32, Was)> = Vec::new();
        for (sheet, worksheet) in self.workbook.worksheets.iter_mut().enumerate() {
            // The evaluation writes, too: that is no change.
            let listed = worksheet.sheet_data.follow_changes(None);
            let from = changes.len();
            changes.extend(
                (listed.cells.iter())
                    .map(|change| (sheet as u32, change.column, change.row, change.was)),
            );
            // The sort is stable, the first record of a cell stays first.
            changes[from..].sort_by_key(|(_, column, row, _)| (*column, *row));
        }
        changes.dedup_by_key(|(sheet, column, row, _)| (*sheet, *column, *row));

        // Before the dependencies are worked out for nothing.
        if changes.iter().any(|(sheet, column, row, was)| {
            let sheet_data = &self.workbook.worksheets[*sheet as usize].sheet_data;
            *was == Was::Array || sheet_data.what_is_at(*row, *column) == Was::Array
        }) {
            return Err(None);
        }

        let known = results.dependencies.take().filter(|known| !known.is_stale());
        let is_new = known.is_none();
        let mut dependencies = match known.or_else(|| Dependencies::build(self).map(Box::new)) {
            Some(dependencies) => dependencies,
            None => return Err(None),
        };
        let mut segments: Vec<Segment> = Vec::new();
        let mut run = Vec::new();
        let mut resized = Vec::new();
        let mut anchors = Vec::new();
        for (sheet, column, row, was) in &changes {
            let (sheet, column, row, was) = (*sheet, *column, *row, *was);
            let sheet_data = &self.workbook.worksheets[sheet as usize].sheet_data;
            let is = sheet_data.what_is_at(row, column);
            if !is_new && was != is {
                if let Some(f) = was.formula() {
                    dependencies.remove(sheet, row, column, f);
                }
                if let Some(f) = is.formula() {
                    dependencies.add(self, sheet, row, column, f);
                }
            }
            if let Some(f) = is.formula() {
                run.push((sheet, row, column, f));
            }
            let (was_anchor, is_anchor) =
                (matches!(was, Was::Single(_)), matches!(is, Was::Single(_)));
            if was_anchor != is_anchor {
                anchors.push((CellReferenceIndex { sheet, row, column }, is_anchor));
            }
            // A formula that reads whole columns stops at the last used row.
            if (was == Was::Absent) != (is == Was::Absent) && !resized.contains(&sheet) {
                let before = results.used_area.get(&sheet).copied();
                let within = before.is_some_and(|(last_row, last_column)| {
                    if is == Was::Absent {
                        row < last_row && column < last_column
                    } else {
                        row <= last_row && column <= last_column
                    }
                });
                if !within {
                    results.used_area.remove(&sheet);
                    resized.push(sheet);
                }
            }
            match segments.last_mut() {
                Some(last)
                    if (last.sheet, last.column, last.last + 1) == (sheet, column, row) =>
                {
                    last.last = row;
                }
                _ => segments.push(Segment {
                    sheet,
                    column,
                    first: row,
                    last: row,
                }),
            }
        }

        let limit = FEW.max(dependencies.count / 2);
        let Some(affected) = dependencies.affected(segments, &run, &resized, limit) else {
            return Err(Some(dependencies));
        };
        self.evaluation.used_area = std::mem::take(&mut results.used_area);
        self.change_anchors(anchors);
        let changed = changes.iter().map(|(sheet, column, row, _)| (*sheet, *row, *column));
        if !self.run_affected(changed, &affected) {
            return Err(Some(dependencies));
        }
        results.evaluation = unique();
        results.used_area = std::mem::take(&mut self.evaluation.used_area);
        results.dependencies = Some(dependencies);
        for (state, (worksheet, formulas)) in (results.sheets.iter_mut())
            .zip(self.workbook.worksheets.iter_mut().zip(&self.parsed_formulas))
        {
            worksheet.sheet_data.follow_changes(Some(results.evaluation));
            if state.formula.is_none() {
                state.formula = formulas.first().map(|(node, _)| Arc::clone(node));
            }
        }
        self.evaluation.results = Some(results);
        self.evaluation.restarts_in_last_evaluation = 0;
        self.evaluation.formulas_run = Some(affected.iter().map(Segment::len).sum());
        self.evaluate_conditional_formatting();
        Ok(())
    }

    /// What `sync_anchor_order` does, for the anchors that came or went.
    fn change_anchors(&mut self, mut changed: Vec<(CellReferenceIndex, bool)>) {
        if changed.is_empty() {
            return;
        }
        let gone: HashSet<CellKey, KeyBuild> =
            changed.iter().filter(|(_, is)| !is).map(|(anchor, _)| key(*anchor)).collect();
        if !gone.is_empty() {
            self.evaluation.anchor_order.retain(|anchor| !gone.contains(&key(*anchor)));
        }
        // New ones follow in natural order.
        changed.retain(|(_, is)| *is);
        changed.sort_unstable_by_key(|(anchor, _)| key(*anchor));
        self.evaluation.anchor_order.extend(changed.into_iter().map(|(anchor, _)| anchor));
    }

    /// Evaluates these formulas, with the results the others hold. `false` if
    /// that did not work out, and everything has to be evaluated.
    fn run_affected(
        &mut self,
        changed: impl Iterator<Item = CellKey>,
        affected: &Affected,
    ) -> bool {
        self.start_pass(&HashSet::default());
        self.evaluation.partial = true;
        // What is not a formula any more, and what is one since.
        for key in changed {
            self.evaluation.cells.remove(&key);
            if !self.links.is_empty() {
                self.links.remove(&key);
            }
        }
        let positions = || {
            affected.iter().flat_map(|segment| {
                (segment.first..=segment.last).map(|row| CellReferenceIndex {
                    sheet: segment.sheet,
                    row,
                    column: segment.column,
                })
            })
        };
        for position in positions() {
            self.evaluation.cells.remove(&key(position));
        }
        for position in positions() {
            // Nobody reads on behalf of an array: there is no root.
            self.evaluate_cell(position);
            if self.evaluation.restart.is_some() || !self.evaluation.circular.is_empty() {
                break;
            }
        }
        let restarts = self.evaluation.restart.take().is_some();
        self.end_pass();
        !restarts && self.evaluation.circular.is_empty()
    }
}

/// Under test every evaluation of part of the formulas is checked: each formula
/// may only read what was known of it, and the outcome has to be the one of a
/// full evaluation. Most tests evaluate once, which is a full evaluation: for
/// them some cells are changed in a copy. So all the tests of the crate, with
/// every function there is, are tests of this.
#[cfg(test)]
impl<'a> Model<'a> {
    pub(crate) fn check_against_a_full_evaluation(&self) {
        let worksheets = &self.workbook.worksheets;
        let cells: usize = worksheets.iter().map(|w| w.sheet_data.formulas().count()).sum();
        let by_chance = (worksheets.iter())
            .flat_map(|w| &w.shared_formulas)
            .any(|formula| formula.contains("RAND"));
        if self.evaluation.is_copy && self.evaluation.formulas_run.is_none()
            || cells == 0
            || cells > 2000
            || by_chance
            || self.computed_ranges.is_some()
        {
            return;
        }
        if self.evaluation.formulas_run.is_some() {
            let mut full = self.copy();
            full.evaluate_all();
            self.assert_same_results(&full);
            return;
        }
        let mut copy = self.copy();
        copy.evaluate_all();
        let numbers: Vec<_> = (worksheets.iter().enumerate())
            .flat_map(|(sheet, w)| w.sheet_data.cells().map(move |found| (sheet, found)))
            .filter(|(_, (_, _, cell))| matches!(**cell, Cell::NumberCell { .. }))
            .map(|(sheet, (row, column, _))| (sheet, row, column))
            .collect();
        for (sheet, row, column) in numbers.iter().step_by(numbers.len() / 6 + 1).copied() {
            let sheet_data = &mut copy.workbook.worksheets[sheet].sheet_data;
            if let Some(Cell::NumberCell { v, .. }) = sheet_data.cell_mut(row, column) {
                *v += 1.0;
            }
            copy.evaluate();
        }
    }

    pub(crate) fn dependencies(&self) -> Option<&Dependencies> {
        self.evaluation.results.as_ref()?.dependencies.as_deref()
    }

    pub(crate) fn copy(&self) -> Model<'a> {
        let mut copy = match Model::from_workbook(self.workbook.clone(), &self.language.code) {
            Ok(model) => model,
            Err(message) => panic!("{message}"),
        };
        // Reading a formula with a mistake again words the error differently.
        for (own, formulas) in copy.parsed_formulas.iter_mut().zip(&self.parsed_formulas) {
            for ((own, _), (node, _)) in own.iter_mut().zip(formulas) {
                *own = Arc::clone(node);
            }
        }
        // What a loop through arrays gives depends on which of them runs first.
        copy.evaluation.anchor_order = self.evaluation.anchor_order.clone();
        copy.evaluation.is_copy = true;
        copy.evaluation.max_depth = self.evaluation.max_depth;
        copy
    }

    pub(crate) fn assert_same_results(&self, full: &Model) {
        for (sheet, (found, expected)) in
            self.workbook.worksheets.iter().zip(&full.workbook.worksheets).enumerate()
        {
            let encode = |w: &crate::types::Worksheet| bitcode::encode(&w.sheet_data);
            if encode(found) != encode(expected) {
                let (a, b) = (found.sheet_data.cells(), expected.sheet_data.cells());
                for (found, expected) in a.zip(b) {
                    assert_eq!(found, expected, "sheet {sheet}");
                }
                panic!("sheet {sheet}");
            }
        }
        let anchors = |model: &Model| {
            let mut all: Vec<_> =
                model.evaluation.anchor_order.iter().map(|anchor| key(*anchor)).collect();
            all.sort_unstable();
            all
        };
        assert_eq!(anchors(self), anchors(full));
        assert_eq!(self.links, full.links);
        let shown = |model: &Model| {
            let mut all: Vec<_> =
                model.cf_cache.iter().map(|(key, found)| (*key, format!("{found:?}"))).collect();
            all.sort();
            all
        };
        assert_eq!(shown(self), shown(full));
    }

    /// A formula is about to read these cells of a sheet.
    pub(crate) fn check_read(&mut self, sheet: u32, rows: (i32, i32), columns: (i32, i32)) {
        if self.abandoned() || self.evaluation.depth == 0 {
            return;
        }
        let Some(cell) = self.evaluation.stack.last().copied() else {
            return;
        };
        let formula =
            self.fetch_cell(cell).as_deref().and_then(crate::evaluation::FormulaCell::of);
        let Some(f) = formula.map(|formula| formula.f) else {
            return;
        };
        let node = Arc::clone(&self.parsed_formulas[cell.sheet as usize][f as usize].0);
        let known = self.evaluation.checked.get(&(cell.sheet, f));
        if !known.is_some_and(|(of, _)| Arc::ptr_eq(of, &node)) {
            let reads = self.reads_of(cell.sheet, f);
            self.evaluation.checked.insert((cell.sheet, f), (Arc::clone(&node), reads));
        }
        let (_, reads) = &self.evaluation.checked[&(cell.sheet, f)];
        assert!(
            self.is_known_to_read(reads, (cell.row, cell.column), sheet, rows, columns),
            "{cell:?} reads sheet {sheet}, rows {rows:?}, columns {columns:?}: {node:?}"
        );
    }
}
