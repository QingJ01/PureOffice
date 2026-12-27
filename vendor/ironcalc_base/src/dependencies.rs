//! pureoffice: which formulas an edit can change.
//!
//! An edit of one cell used to run every formula of the workbook again. What a
//! formula reads can be told from its text: the references in it, and nothing
//! else, but for the functions listed in `always_runs`. So this keeps, for the
//! ranges the formulas name, who reads them, and gives for a list of changed
//! cells every formula that reads one of them, or reads one that does. It may
//! name too many (`IF` reads one of its branches), never too few.
//!
//! * Formulas are kept in **groups**: those of one column with the same text
//!   relative to their cell, which is what filling down makes. A column of a
//!   hundred thousand formulas is one group with one run of rows, so a sheet
//!   costs what its different formulas cost.
//! * What a group reads is an **entry**: a rectangle around everything its rows
//!   read through one reference. Entries are found by position, over tiles as
//!   large as they are; which rows of the group read the changed cells then
//!   follows from the reference.
//!
//! What the list is good for, and when everything has to run after all, is up
//! to `Model::evaluate_changes`.

use std::collections::HashMap;

use crate::constants::{LAST_COLUMN, LAST_ROW};
use crate::evaluation::KeyBuild;
use crate::expressions::parser::Node;
use crate::functions::Function;
use crate::model::{Model, ParsedDefinedName};

/// One end of a reference: a row or a column, or how far it is from the cell.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct Coordinate {
    absolute: bool,
    value: i32,
}

impl Coordinate {
    fn at(self, own: i32) -> i32 {
        if self.absolute {
            self.value
        } else {
            self.value + own
        }
    }
}

const OWN: Coordinate = Coordinate {
    absolute: false,
    value: 0,
};

/// The rows, or the columns, of a reference. Not always in order.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct Extent {
    from: Coordinate,
    to: Coordinate,
}

impl Extent {
    fn one(at: Coordinate) -> Extent {
        Extent { from: at, to: at }
    }

    fn at(self, own: i32) -> (i32, i32) {
        let (from, to) = (self.from.at(own), self.to.at(own));
        (from.min(to), from.max(to))
    }

    /// The positions, among all there are, for which this meets `first..=last`.
    fn meeting(self, first: i32, last: i32) -> (i32, i32) {
        // It does if its larger end is not before `first` and its smaller one
        // not after `last`.
        let (mut low, mut high) = (i32::MIN, i32::MAX);
        match (self.from.absolute, self.to.absolute) {
            (true, true) => {
                let (from, to) = self.at(0);
                if to < first || from > last {
                    return (1, 0);
                }
            }
            (false, false) => {
                let (from, to) = self.at(0);
                low = first.saturating_sub(to);
                high = last.saturating_sub(from);
            }
            _ => {
                let (fixed, moving) = if self.from.absolute {
                    (self.from.value, self.to.value)
                } else {
                    (self.to.value, self.from.value)
                };
                if fixed < first {
                    low = first.saturating_sub(moving);
                }
                if fixed > last {
                    high = last.saturating_sub(moving);
                }
            }
        }
        (low, high)
    }

    /// How long it is, if that is the same everywhere.
    fn length(self) -> Option<i32> {
        (self.from.absolute == self.to.absolute)
            .then(|| (self.to.value - self.from.value).abs() + 1)
    }

    /// Whether this is at least as long as `other` wherever the formula is.
    fn covers(self, other: Extent) -> bool {
        match (self.length(), other.length()) {
            (Some(own), Some(other)) => own >= other,
            _ => self == other,
        }
    }

    /// Whether both ends are the same in no cell or in all of them.
    fn is_plain(self) -> bool {
        self.from.absolute == self.to.absolute
    }

    fn is_one(self) -> bool {
        self.from == self.to
    }
}

/// A reference in a formula.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) struct Reference {
    sheet: u32,
    rows: Extent,
    columns: Extent,
}

impl Reference {
    /// The reference a node is, if it is one.
    fn of(node: &Node) -> Option<Reference> {
        let coordinate = |absolute: &bool, value: &i32| Coordinate {
            absolute: *absolute,
            value: *value,
        };
        match node {
            Node::ReferenceKind {
                sheet_index,
                absolute_row,
                absolute_column,
                row,
                column,
                ..
            } => Some(Reference {
                sheet: *sheet_index,
                rows: Extent::one(coordinate(absolute_row, row)),
                columns: Extent::one(coordinate(absolute_column, column)),
            }),
            Node::RangeKind {
                sheet_index,
                absolute_row1,
                absolute_column1,
                row1,
                column1,
                absolute_row2,
                absolute_column2,
                row2,
                column2,
                ..
            } => Some(Reference {
                sheet: *sheet_index,
                rows: Extent {
                    from: coordinate(absolute_row1, row1),
                    to: coordinate(absolute_row2, row2),
                },
                columns: Extent {
                    from: coordinate(absolute_column1, column1),
                    to: coordinate(absolute_column2, column2),
                },
            }),
            _ => None,
        }
    }

    fn fixed(sheet: u32, rows: (i32, i32), columns: (i32, i32)) -> Reference {
        let extent = |(from, to)| Extent {
            from: Coordinate {
                absolute: true,
                value: from,
            },
            to: Coordinate {
                absolute: true,
                value: to,
            },
        };
        Reference {
            sheet,
            rows: extent(rows),
            columns: extent(columns),
        }
    }

    /// Whether functions stop at the last used row or column in it.
    fn is_open(self) -> bool {
        self.rows.length() == Some(LAST_ROW) || self.columns.length() == Some(LAST_COLUMN)
    }

    /// The rectangle a formula in this cell reads.
    #[cfg(test)]
    fn contains(self, own: (i32, i32), sheet: u32, rows: (i32, i32), columns: (i32, i32)) -> bool {
        let (top, bottom) = self.rows.at(own.0);
        let (left, right) = self.columns.at(own.1);
        sheet == self.sheet
            && (top <= rows.0 && rows.1 <= bottom)
            && (left <= columns.0 && columns.1 <= right)
    }
}

/// Everything a formula reads.
#[derive(Clone, Default, PartialEq, Debug)]
pub(crate) struct Reads {
    references: Vec<Reference>,
    /// It also depends on something else, or on which cells only shows when it
    /// runs.
    always: bool,
}

/// Functions whose value does not follow from the cells their arguments name:
/// the time, chance, a reference worked out from a text or a number, and what
/// can be asked about the workbook besides its cells, such as which rows are
/// hidden. They run in every evaluation.
fn always_runs(function: &Function) -> bool {
    matches!(
        function,
        Function::Now
            | Function::Today
            | Function::Rand
            | Function::Randbetween
            | Function::Randarray
            | Function::Offset
            | Function::Indirect
            | Function::Cell
            | Function::Info
            | Function::Sheet
            | Function::Sheets
            | Function::Subtotal
    )
}

/// Functions that walk one range and read the others in parallel, whatever
/// their size: the range walked and those read beside it.
fn parallel_ranges<'n>(function: &Function, args: &'n [Node]) -> Option<(&'n Node, Vec<&'n Node>)> {
    let every_other = |from: usize| args.iter().skip(from).step_by(2).collect();
    match function {
        Function::Sumif | Function::Averageif => Some((args.get(2)?, vec![args.first()?])),
        Function::Sumifs | Function::Averageifs | Function::Minifs | Function::Maxifs => {
            Some((args.first()?, every_other(1)))
        }
        Function::Countifs => Some((args.first()?, every_other(2))),
        _ => None,
    }
}

impl<'a> Model<'a> {
    /// What the formula `f` of a sheet reads.
    pub(crate) fn reads_of(&self, sheet: u32, f: i32) -> Reads {
        let mut reads = Reads::default();
        match self
            .parsed_formulas
            .get(sheet as usize)
            .and_then(|formulas| formulas.get(f as usize))
        {
            Some((node, _)) => {
                self.collect_reads(node, sheet, &mut Vec::new(), &mut reads);
            }
            // Not expected.
            None => reads.always = true,
        }
        reads
    }

    fn collect_reads(&self, node: &Node, sheet: u32, names: &mut Vec<String>, reads: &mut Reads) {
        use Node::*;
        match node {
            BooleanKind(_)
            | NumberKind(_)
            | StringKind(_)
            | WrongReferenceKind { .. }
            | WrongRangeKind { .. }
            | ArrayKind(_)
            | TableNameKind(_)
            // Bound to something else in the formula.
            | NamedVariableKind { .. }
            | ErrorKind(_)
            | ParseErrorKind { .. }
            | EmptyArgKind => {}
            ReferenceKind { .. } | RangeKind { .. } => {
                reads.references.extend(Reference::of(node));
            }
            // The ends are worked out, and so is the size of a spilled array.
            OpRangeKind { .. } | SpillRangeOperator { .. } => reads.always = true,
            OpConcatenateKind { left, right }
            | OpSumKind { left, right, .. }
            | OpProductKind { left, right, .. }
            | OpPowerKind { left, right }
            | CompareKind { left, right, .. } => {
                self.collect_reads(left, sheet, names, reads);
                self.collect_reads(right, sheet, names, reads);
            }
            UnaryKind { right, .. } => self.collect_reads(right, sheet, names, reads),
            FunctionKind { kind, args } => {
                reads.always |= always_runs(kind);
                if let Some((walked, beside)) = parallel_ranges(kind, args) {
                    // A smaller one is read beyond its end.
                    let walked = self.reference_of(walked);
                    reads.always |= !beside.into_iter().all(|other| {
                        match (walked, self.reference_of(other)) {
                            (Some(walked), Some(other)) => {
                                other.rows.covers(walked.rows)
                                    && other.columns.covers(walked.columns)
                            }
                            _ => false,
                        }
                    });
                }
                for arg in args {
                    self.collect_reads(arg, sheet, names, reads);
                }
            }
            LambdaDefKind { body, .. } => self.collect_reads(body, sheet, names, reads),
            LambdaCallKind { lambda, args } => {
                self.collect_reads(lambda, sheet, names, reads);
                for arg in args {
                    self.collect_reads(arg, sheet, names, reads);
                }
            }
            NamedFunctionKind { id, name, args } => {
                if id.is_none() {
                    let name = name.to_lowercase();
                    let found = self
                        .parsed_defined_names
                        .get(&(Some(sheet), name.clone()))
                        .or_else(|| self.parsed_defined_names.get(&(None, name.clone())));
                    self.collect_name_reads(&name, found, sheet, names, reads);
                }
                for arg in args {
                    self.collect_reads(arg, sheet, names, reads);
                }
            }
            DefinedNameKind((name, scope, _)) => {
                if let Ok(found) = self.get_parsed_defined_name(name, *scope) {
                    let name = name.to_lowercase();
                    self.collect_name_reads(&name, found.as_ref(), sheet, names, reads);
                }
            }
            ImplicitIntersection { child, .. } => match Reference::of(child) {
                Some(reference) => reads.references.extend(intersections(reference)),
                None => self.collect_reads(child, sheet, names, reads),
            },
        }
    }

    fn collect_name_reads(
        &self,
        name: &str,
        meaning: Option<&ParsedDefinedName>,
        sheet: u32,
        names: &mut Vec<String>,
        reads: &mut Reads,
    ) {
        match meaning {
            Some(ParsedDefinedName::LambdaDefinition(_, body)) => {
                // One that calls itself reads what it reads the first time.
                if !names.iter().any(|known| known == name) {
                    names.push(name.to_string());
                    self.collect_reads(body, sheet, names, reads);
                }
            }
            Some(meaning) => match named_reference(meaning) {
                Some(reference) => reads.references.push(reference),
                None => {
                    reads.always |= !matches!(meaning, ParsedDefinedName::InvalidDefinedNameFormula)
                }
            },
            None => {}
        }
    }

    /// The reference an argument is, by itself or by name.
    fn reference_of(&self, node: &Node) -> Option<Reference> {
        match node {
            Node::DefinedNameKind((name, scope, _)) => {
                named_reference(&self.get_parsed_defined_name(name, *scope).ok()??)
            }
            _ => Reference::of(node),
        }
    }

    /// For the tests, which check it on every read: whether a formula was known
    /// to read these cells.
    #[cfg(test)]
    pub(crate) fn is_known_to_read(
        &self,
        reads: &Reads,
        own: (i32, i32),
        sheet: u32,
        rows: (i32, i32),
        columns: (i32, i32),
    ) -> bool {
        reads.always
            || reads
                .references
                .iter()
                .any(|reference| reference.contains(own, sheet, rows, columns))
    }
}

fn named_reference(meaning: &ParsedDefinedName) -> Option<Reference> {
    match meaning {
        ParsedDefinedName::CellReference(cell) => Some(Reference::fixed(
            cell.sheet,
            (cell.row, cell.row),
            (cell.column, cell.column),
        )),
        ParsedDefinedName::RangeReference(range) if range.left.sheet == range.right.sheet => {
            Some(Reference::fixed(
                range.left.sheet,
                (range.left.row, range.right.row),
                (range.left.column, range.right.column),
            ))
        }
        _ => None,
    }
}

/// What the intersection of a cell with a range reads (`implicit_intersection`):
/// one cell in the row or the column of the formula, not the whole range. In
/// a table with a formula in every row that is the difference between one of
/// them and all.
fn intersections(range: Reference) -> Vec<Reference> {
    let Reference { rows, columns, .. } = range;
    if !rows.is_plain() || !columns.is_plain() || (rows.is_one() && columns.is_one()) {
        return vec![range];
    }
    let mut found = Vec::new();
    if columns.is_one() {
        found.push(Reference {
            rows: Extent::one(OWN),
            ..range
        });
    }
    if rows.is_one() {
        found.push(Reference {
            columns: Extent::one(OWN),
            ..range
        });
    }
    found
}

/// Rows `first..=last` of a column.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) struct Segment {
    pub(crate) sheet: u32,
    pub(crate) column: i32,
    pub(crate) first: i32,
    pub(crate) last: i32,
}

impl Segment {
    pub(crate) fn len(&self) -> usize {
        (self.last - self.first + 1) as usize
    }
}

/// What a formula reads, as a stretch of `Dependencies::references`.
#[derive(Clone, Copy)]
struct Formula {
    first: u32,
    count: u32,
    always: bool,
}

/// The cells of a column that hold the same formula.
struct Group {
    sheet: u32,
    column: i32,
    formula: Formula,
    /// Some of them are, or were, anchors of arrays with other cells.
    has_arrays: bool,
    /// Rows `(first, last)`, in order, with something else in between.
    runs: Vec<(i32, i32)>,
    /// The rows its entries are good for.
    covered: (i32, i32),
}

/// Around everything that rows of a group read through one reference.
struct Entry {
    group: u32,
    reference: u32,
    sheet: u32,
    rows: (i32, i32),
    columns: (i32, i32),
}

/// How large a tile is, as powers of two: rows and columns.
type Level = (u8, u8);

const NONE: u32 = u32::MAX;

/// Entries are gone through one by one up to this many per tile, so a tile need
/// not be smaller than this. Fewer tiles are less to keep.
const SMALLEST: Level = (3, 2);

/// A workbook with more different formulas than this is evaluated whole: what
/// is kept here would weigh more than its cells.
const MAX_ENTRIES: usize = 3_000_000;

/// Who reads what, for every formula of the workbook.
#[derive(Default)]
pub(crate) struct Dependencies {
    references: Vec<Reference>,
    /// By sheet and index of the formula.
    formulas: Vec<Vec<Option<Formula>>>,
    groups: Vec<Group>,
    group_of: HashMap<(u32, i32, i32), u32, KeyBuild>,
    /// Groups that run in every evaluation.
    always: Vec<u32>,
    /// Groups that read whole rows or columns, and of which sheet.
    open: Vec<(u32, u32)>,
    entries: Vec<Entry>,
    /// The first of the entries of a tile, in `next`.
    tiles: HashMap<(u32, u32, i32, i32), u32, KeyBuild>,
    /// An entry, and where the next one of the same tile is.
    next: Vec<(u32, u32)>,
    /// The sizes of tile in use, by sheet.
    levels: Vec<Vec<Level>>,
    /// Formula cells.
    pub(crate) count: usize,
    /// Entries there were when this was built.
    built_with: usize,
}

/// The rows of each group that have to run.
pub(crate) type Affected = Vec<Segment>;

impl Dependencies {
    /// `None` if there are too many.
    pub(crate) fn build(model: &Model) -> Option<Dependencies> {
        let mut built = Dependencies::default();
        for (sheet, worksheet) in model.workbook.worksheets.iter().enumerate() {
            if worksheet.shared_formulas.is_empty() {
                continue;
            }
            let sheet = sheet as u32;
            // The last formula in each column, with its group: most often it is
            // the one of the next row, too.
            let mut last: Vec<(i32, u32)> = Vec::new();
            for (row, column, f, is_array) in worksheet.sheet_data.formulas() {
                if last.len() <= column as usize {
                    last.resize(column as usize + 1, (-1, NONE));
                }
                let known = &mut last[column as usize];
                if known.0 != f {
                    *known = (f, built.group(model, sheet, column, f));
                }
                let group = &mut built.groups[known.1 as usize];
                group.has_arrays |= is_array;
                match group.runs.last_mut() {
                    Some((_, end)) if *end == row - 1 => *end = row,
                    _ => group.runs.push((row, row)),
                }
                built.count += 1;
            }
            if built.groups.len() > MAX_ENTRIES {
                return None;
            }
        }
        for group in 0..built.groups.len() {
            let runs = &mut built.groups[group].runs;
            runs.shrink_to_fit();
            if let (Some(first), Some(last)) = (runs.first(), runs.last()) {
                let rows = (first.0, last.1);
                built.cover(group as u32, rows);
            }
            if built.entries.len() > MAX_ENTRIES {
                return None;
            }
        }
        built.built_with = built.entries.len();
        Some(built)
    }

    /// Edits have left more behind than there is.
    pub(crate) fn is_stale(&self) -> bool {
        self.entries.len() > 2 * self.built_with + 10_000
    }

    /// The group of a formula in a column, made if there is none.
    fn group(&mut self, model: &Model, sheet: u32, column: i32, f: i32) -> u32 {
        let next = self.groups.len() as u32;
        let group = *self.group_of.entry((sheet, column, f)).or_insert(next);
        if group == next {
            let formula = self.formula(model, sheet, f);
            self.groups.push(Group {
                sheet,
                column,
                formula,
                has_arrays: false,
                runs: Vec::with_capacity(1),
                covered: (1, 0),
            });
            if formula.always {
                self.always.push(group);
            }
            for reference in self.references_of(formula) {
                let sheet = self.references[reference].sheet;
                if self.references[reference].is_open() {
                    self.open.push((sheet, group));
                }
            }
        }
        group
    }

    fn formula(&mut self, model: &Model, sheet: u32, f: i32) -> Formula {
        let (sheet_index, index) = (sheet as usize, f as usize);
        if self.formulas.len() <= sheet_index {
            self.formulas.resize_with(sheet_index + 1, Vec::new);
        }
        let formulas = &mut self.formulas[sheet_index];
        if formulas.len() <= index {
            formulas.resize(index + 1, None);
        }
        if let Some(formula) = formulas[index] {
            return formula;
        }
        let reads = model.reads_of(sheet, f);
        let formula = Formula {
            first: self.references.len() as u32,
            count: reads.references.len() as u32,
            always: reads.always,
        };
        self.references.extend(reads.references);
        formulas[index] = Some(formula);
        formula
    }

    fn references_of(&self, formula: Formula) -> std::ops::Range<usize> {
        formula.first as usize..(formula.first + formula.count) as usize
    }

    /// Makes the entries for these rows of a group, which are in none yet.
    fn cover(&mut self, group: u32, rows: (i32, i32)) {
        let Group {
            column, formula, ..
        } = self.groups[group as usize];
        for reference in self.references_of(formula) {
            let Reference {
                sheet,
                rows: read_rows,
                columns: read_columns,
            } = self.references[reference];
            let (first, last) = (read_rows.at(rows.0), read_rows.at(rows.1));
            let read = (first.0.min(last.0).max(1), first.1.max(last.1).min(LAST_ROW));
            let (left, right) = read_columns.at(column);
            let columns = (left.max(1), right.min(LAST_COLUMN));
            if read.0 <= read.1 && columns.0 <= columns.1 {
                self.add_entry(Entry {
                    group,
                    reference: reference as u32,
                    sheet,
                    rows: read,
                    columns,
                });
            }
        }
        let covered = &mut self.groups[group as usize].covered;
        *covered = if covered.0 > covered.1 {
            rows
        } else {
            (covered.0.min(rows.0), covered.1.max(rows.1))
        };
    }

    fn add_entry(&mut self, entry: Entry) {
        let size = |(from, to): (i32, i32), least: u8| {
            // The power of two that is not less than the length.
            least.max((32 - (to - from).leading_zeros()) as u8)
        };
        let level = (size(entry.rows, SMALLEST.0), size(entry.columns, SMALLEST.1));
        let sheet = entry.sheet as usize;
        if self.levels.len() <= sheet {
            self.levels.resize_with(sheet + 1, Vec::new);
        }
        if !self.levels[sheet].contains(&level) {
            self.levels[sheet].push(level);
        }
        let index = self.entries.len() as u32;
        for row in entry.rows.0 >> level.0..=entry.rows.1 >> level.0 {
            for column in entry.columns.0 >> level.1..=entry.columns.1 >> level.1 {
                let tile = tile(entry.sheet, level, row, column);
                let first = self.tiles.entry(tile).or_insert(NONE);
                self.next.push((index, *first));
                *first = self.next.len() as u32 - 1;
            }
        }
        self.entries.push(entry);
    }

    /// A formula was put into a cell.
    pub(crate) fn add(&mut self, model: &Model, sheet: u32, row: i32, column: i32, f: i32) {
        let index = self.group(model, sheet, column, f);
        let group = &mut self.groups[index as usize];
        let mut added = Vec::new();
        insert(&mut group.runs, (row, row), &mut added);
        self.count += added.len();
        let (first, last) = group.covered;
        // Twice as far as there are rows: a column filled one cell at a time
        // makes few entries.
        let length = (last - first + 1).max(0);
        if first > last {
            self.cover(index, (row, row));
        } else if row > last {
            self.cover(index, (last + 1, row.max(last.saturating_add(length)).min(LAST_ROW)));
        } else if row < first {
            self.cover(index, (row.min(first - length).max(1), first - 1));
        }
    }

    /// This formula has an array now that takes more than its cell.
    pub(crate) fn note_array(&mut self, sheet: u32, column: i32, f: i32) {
        if let Some(group) = self.group_of.get(&(sheet, column, f)) {
            self.groups[*group as usize].has_arrays = true;
        }
    }

    /// The formula of a cell is gone.
    pub(crate) fn remove(&mut self, sheet: u32, row: i32, column: i32, f: i32) {
        let Some(group) = self.group_of.get(&(sheet, column, f)) else {
            return;
        };
        let runs = &mut self.groups[*group as usize].runs;
        let at = runs.partition_point(|(_, last)| *last < row);
        match runs.get(at).copied() {
            Some((first, last)) if first <= row => {
                self.count -= 1;
                match (first == row, last == row) {
                    (true, true) => {
                        runs.remove(at);
                    }
                    (true, false) => runs[at].0 = row + 1,
                    (false, true) => runs[at].1 = row - 1,
                    (false, false) => {
                        runs[at].1 = row - 1;
                        runs.insert(at + 1, (row + 1, last));
                    }
                }
            }
            _ => {}
        }
    }

    /// Every formula that has to run when these cells changed: `run` are the
    /// formulas among them. `resized` are the sheets whose used area is another
    /// one. `None` if there are more than `limit`, or an array is among them.
    pub(crate) fn affected(
        &self,
        changed: Vec<Segment>,
        run: &[(u32, i32, i32, i32)],
        resized: &[u32],
        limit: usize,
    ) -> Option<Affected> {
        let mut found = Found {
            rows: HashMap::default(),
            todo: changed,
            count: 0,
        };
        for (sheet, row, column, f) in run {
            if let Some(group) = self.group_of.get(&(*sheet, *column, *f)) {
                self.mark(*group, (*row, *row), &mut found)?;
            }
        }
        for group in &self.always {
            self.mark(*group, (1, LAST_ROW), &mut found)?;
        }
        for (sheet, group) in &self.open {
            if resized.contains(sheet) {
                self.mark(*group, (1, LAST_ROW), &mut found)?;
            }
        }
        while let Some(segment) = found.todo.pop() {
            if found.count > limit {
                return None;
            }
            self.mark_readers(segment, &mut found)?;
        }
        if found.count > limit {
            return None;
        }
        // The groups are in the order in which a full evaluation comes to them.
        let mut groups: Vec<_> = found.rows.into_iter().collect();
        groups.sort_unstable_by_key(|(group, _)| *group);
        let mut affected = Vec::new();
        for (group, rows) in groups {
            let Group { sheet, column, .. } = self.groups[group as usize];
            affected.extend(rows.into_iter().map(|(first, last)| Segment {
                sheet,
                column,
                first,
                last,
            }));
        }
        Some(affected)
    }

    fn mark_readers(&self, segment: Segment, found: &mut Found) -> Option<()> {
        let Segment {
            sheet,
            column,
            first,
            last,
        } = segment;
        let levels = match self.levels.get(sheet as usize) {
            Some(levels) => &levels[..],
            None => &[],
        };
        let tiles: i64 =
            levels.iter().map(|(rows, _)| 1 + ((last >> rows) - (first >> rows)) as i64).sum();
        if tiles > self.entries.len() as i64 {
            for entry in &self.entries {
                self.mark_reader(entry, segment, found)?;
            }
            return Some(());
        }
        for level in levels {
            for row in first >> level.0..=last >> level.0 {
                let mut next = match self.tiles.get(&tile(sheet, *level, row, column >> level.1)) {
                    Some(next) => *next,
                    None => continue,
                };
                while next != NONE {
                    let (entry, following) = self.next[next as usize];
                    self.mark_reader(&self.entries[entry as usize], segment, found)?;
                    next = following;
                }
            }
        }
        Some(())
    }

    fn mark_reader(&self, entry: &Entry, segment: Segment, found: &mut Found) -> Option<()> {
        if entry.sheet != segment.sheet
            || !(entry.columns.0..=entry.columns.1).contains(&segment.column)
            || entry.rows.0 > segment.last
            || entry.rows.1 < segment.first
        {
            return Some(());
        }
        let rows = self.references[entry.reference as usize].rows;
        self.mark(entry.group, rows.meeting(segment.first, segment.last), found)
    }

    /// Marks the formulas of a group in these rows, and what reads them.
    fn mark(&self, index: u32, (first, last): (i32, i32), found: &mut Found) -> Option<()> {
        let group = &self.groups[index as usize];
        let from = group.runs.partition_point(|(_, end)| *end < first);
        let runs = group.runs[from..].iter().take_while(|(start, _)| *start <= last);
        let mut added = Vec::new();
        for (start, end) in runs {
            let marked = found.rows.entry(index).or_default();
            insert(marked, (first.max(*start), last.min(*end)), &mut added);
        }
        if group.has_arrays && !added.is_empty() {
            return None;
        }
        for (first, last) in added {
            found.count += (last - first + 1) as usize;
            found.todo.push(Segment {
                sheet: group.sheet,
                column: group.column,
                first,
                last,
            });
        }
        Some(())
    }

    /// About how many bytes this takes.
    #[cfg(test)]
    pub(crate) fn size(&self) -> usize {
        use std::mem::size_of;
        // A map keeps a byte more for each place, and an eighth of them free.
        fn map<K, V, S>(map: &HashMap<K, V, S>) -> usize {
            map.capacity() * 8 / 7 * (size_of::<(K, V)>() + 1)
        }
        self.references.capacity() * size_of::<Reference>()
            + self.formulas.iter().map(Vec::capacity).sum::<usize>() * size_of::<Option<Formula>>()
            + self.groups.capacity() * size_of::<Group>()
            + self.groups.iter().map(|group| group.runs.capacity() * 8).sum::<usize>()
            + map(&self.group_of)
            + self.entries.capacity() * size_of::<Entry>()
            + map(&self.tiles)
            + self.next.capacity() * size_of::<(u32, u32)>()
    }
}

fn tile(sheet: u32, level: Level, row: i32, column: i32) -> (u32, u32, i32, i32) {
    (sheet, (level.0 as u32) << 8 | level.1 as u32, column, row)
}

/// The search for what is affected.
struct Found {
    /// By group.
    rows: HashMap<u32, Vec<(i32, i32)>, KeyBuild>,
    /// Cells with a new value whose readers are not marked yet.
    todo: Vec<Segment>,
    /// Formulas.
    count: usize,
}

/// Adds `first..=last` to a list of intervals, in order and with gaps between
/// them, and the part that was not in it to `added`.
fn insert(intervals: &mut Vec<(i32, i32)>, (first, last): (i32, i32), added: &mut Vec<(i32, i32)>) {
    // Those that overlap it or touch it become one with it.
    let from = intervals.partition_point(|(_, end)| *end < first - 1);
    let mut to = from;
    let mut whole = (first, last);
    let mut missing = first;
    while let Some((start, end)) = intervals.get(to).filter(|(start, _)| *start <= last + 1) {
        if missing < *start {
            added.push((missing, last.min(*start - 1)));
        }
        missing = missing.max(*end + 1);
        whole = (whole.0.min(*start), whole.1.max(*end));
        to += 1;
    }
    if missing <= last {
        added.push((missing, last));
    }
    intervals.splice(from..to, [whole]);
}
