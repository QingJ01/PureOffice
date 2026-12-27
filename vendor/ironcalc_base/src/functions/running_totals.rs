//! pureoffice: totals over ranges that many formulas share.
//!
//! `SUM(A$1:A5)` filled down reads its first cells once for every formula below
//! them, and `COUNTIF(A$1:A$900,A5)` reads the whole range every time: `n`
//! formulas cost `n²`. Within one pass of the evaluation a cell keeps its value
//! once every formula it depends on is evaluated, so what one formula worked
//! out holds for the next:
//!
//! * SUM, AVERAGE, COUNT, COUNTA, MIN and MAX of a range continue from the
//!   totals of the rows above that a formula with the same first cell left.
//! * The functions that take criteria (COUNTIF, SUMIFS and their relatives)
//!   ask an index where the values equal to the first criterion are, and with
//!   that criterion alone what the cells of the sum range there come to.
//!   Comparisons and wildcards read the cells.
//!
//! Every total is what going through the cells one after another gives, to the
//! last bit: they are added in the same order, starting from the same zero.
//! That is why a range is only ever extended downwards. And nothing is read
//! that the function would not have read, nor earlier than it would have: a
//! read can close a loop of formulas, or contradict an array.
//!
//! The first formula to ask for a range only leaves a note. A range used once
//! costs nothing more than before.

use std::collections::hash_map::Entry;
use std::collections::{BTreeMap, HashMap};

use crate::calc_result::{CalcResult, Range};
use crate::evaluation::KeyBuild;
use crate::expressions::token::Error;
use crate::expressions::types::CellReferenceIndex;
use crate::functions::util::{build_criteria, equality_criterion, EqualTo};
use crate::model::Model;
use crate::number_format::parse_finite_number;

/// What a number of cells, one after another, come to.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Totals {
    pub(crate) sum: f64,
    /// Not a number until there is one.
    pub(crate) min: f64,
    pub(crate) max: f64,
    /// How many are numbers.
    pub(crate) numbers: f64,
    /// How many are not empty.
    pub(crate) filled: f64,
}

impl Default for Totals {
    fn default() -> Self {
        Totals {
            sum: 0.0,
            min: f64::NAN,
            max: f64::NAN,
            numbers: 0.0,
            filled: 0.0,
        }
    }
}

impl Totals {
    fn add(&mut self, value: &CalcResult) {
        match value {
            CalcResult::Number(value) => {
                self.sum += value;
                self.min = value.min(self.min);
                self.max = value.max(self.max);
                self.numbers += 1.0;
            }
            CalcResult::EmptyCell | CalcResult::EmptyArg => return,
            _ => {}
        }
        self.filled += 1.0;
    }
}

/// The totals of a range down to each of its rows.
#[derive(Default)]
struct Running {
    rows: Vec<Totals>,
    /// The first error, for the functions that stop at it.
    error: Option<CellReferenceIndex>,
}

/// A number as a key. Zero has one sign.
#[derive(Clone, Copy, Debug)]
struct Ordered(f64);

impl Ordered {
    fn new(value: f64) -> Ordered {
        Ordered(value + 0.0)
    }
}

impl PartialEq for Ordered {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other).is_eq()
    }
}

impl Eq for Ordered {}

impl PartialOrd for Ordered {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for Ordered {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        self.0.total_cmp(&other.0)
    }
}

/// Numbers closer than `f64::EPSILON` are equal to a criterion. This is a
/// little wider, to find the candidates in the sorted list.
const NEAR: f64 = 1e-15;

/// Where each value of a range is. Cells are counted along the rows.
#[derive(Default)]
struct CriteriaIndex {
    /// How many rows it covers.
    rows: i32,
    /// The cells that hold the same value, in order; the maps below give the
    /// place in this list.
    groups: Vec<Vec<u32>>,
    numbers: BTreeMap<Ordered, usize>,
    /// In lower case.
    texts: HashMap<String, usize>,
    /// The texts that read as a number, which equal it.
    numerals: BTreeMap<Ordered, Vec<usize>>,
    errors: Vec<(Error, usize)>,
    no: Option<usize>,
    yes: Option<usize>,
    empty: Option<usize>,
    /// For a group and the first cell of a sum range, the totals of the cells
    /// there, down to each cell of the group.
    totals: HashMap<(usize, CellReferenceIndex), Vec<Totals>>,
}

impl CriteriaIndex {
    fn push_row(&mut self, values: &[CalcResult]) {
        for (column, value) in values.iter().enumerate() {
            let position = self.rows as u32 * values.len() as u32 + column as u32;
            let next = self.groups.len();
            let group = match value {
                CalcResult::Number(value) if value.is_finite() => {
                    *self.numbers.entry(Ordered::new(*value)).or_insert(next)
                }
                CalcResult::String(text) => {
                    let group = *self.texts.entry(text.to_lowercase()).or_insert(next);
                    if let (true, Some(value)) = (group == next, parse_finite_number(text)) {
                        self.numerals.entry(Ordered::new(value)).or_default().push(group);
                    }
                    group
                }
                CalcResult::Boolean(true) => *self.yes.get_or_insert(next),
                CalcResult::Boolean(false) => *self.no.get_or_insert(next),
                CalcResult::EmptyCell => *self.empty.get_or_insert(next),
                CalcResult::Error { error, .. } => {
                    match self.errors.iter().find(|(other, _)| other == error) {
                        Some((_, group)) => *group,
                        None => {
                            self.errors.push((error.clone(), next));
                            next
                        }
                    }
                }
                // Equal to nothing.
                _ => continue,
            };
            if group == next {
                self.groups.push(Vec::new());
            }
            self.groups[group].push(position);
        }
        self.rows += 1;
    }

    /// The groups of the values equal to `target`.
    fn find(&self, target: &EqualTo) -> Vec<usize> {
        let mut found = Vec::new();
        match target {
            EqualTo::Number(target) => {
                found.extend(near(&self.numbers, *target));
                found.extend(near(&self.numerals, *target).flatten());
            }
            EqualTo::Text(target) => {
                found.extend(self.texts.get(target));
                if target.is_empty() {
                    found.extend(self.empty);
                }
            }
            EqualTo::Boolean(true) => found.extend(self.yes),
            EqualTo::Boolean(false) => found.extend(self.no),
            EqualTo::Error(target) => found.extend(
                self.errors
                    .iter()
                    .filter(|(error, _)| error.to_string() == *target)
                    .map(|(_, group)| *group),
            ),
            EqualTo::Empty => found.extend(near(&self.numbers, 0.0)),
        }
        found
    }

    /// How many cells of a group come before `end`.
    fn count(&self, group: usize, end: u32) -> usize {
        let cells = &self.groups[group];
        match cells.last() {
            Some(last) if *last >= end => cells.partition_point(|position| *position < end),
            _ => cells.len(),
        }
    }

    /// The cells before `end` of all the groups, in order.
    fn cells(&self, groups: &[usize], end: u32) -> Vec<u32> {
        let mut cells = Vec::new();
        for group in groups {
            cells.extend_from_slice(&self.groups[*group][..self.count(*group, end)]);
        }
        if groups.len() > 1 {
            cells.sort_unstable();
        }
        cells
    }
}

fn near<T>(values: &BTreeMap<Ordered, T>, target: f64) -> impl Iterator<Item = &T> {
    // A target that is no number has an empty range, not one that ends before
    // it starts.
    let (from, to) = if target.is_finite() {
        (target - NEAR, target + NEAR)
    } else {
        (0.0, 0.0)
    };
    values
        .range(Ordered(from)..=Ordered(to))
        .filter(move |(value, _)| (value.0 - target).abs() < f64::EPSILON)
        .map(|(_, found)| found)
}

/// First cell and last column of a range.
type Start = (CellReferenceIndex, i32);

/// The totals and indexes of the current pass.
pub(crate) struct RangeTotals {
    running: HashMap<Start, Running, KeyBuild>,
    criteria: HashMap<Start, CriteriaIndex, KeyBuild>,
    /// Rows kept in all of them.
    size: usize,
    /// Goes up when everything is dropped, for a formula that was adding to it.
    generation: u32,
    /// Shorter ranges are always read.
    pub(crate) min_rows: i32,
    /// Formulas that did not read the whole range, in the last `evaluate()`.
    /// For tests and tuning.
    pub(crate) hits: u32,
}

impl Default for RangeTotals {
    fn default() -> Self {
        RangeTotals {
            running: HashMap::default(),
            criteria: HashMap::default(),
            size: 0,
            generation: 0,
            min_rows: 32,
            hits: 0,
        }
    }
}

/// All of them together hold at most this many rows; beyond it they are dropped
/// and worked out again as they are needed.
const MAX_SIZE: usize = 2_000_000;

/// Wider ranges are read. Keeps the count of the cells within 32 bits.
const MAX_WIDTH: i32 = 256;

impl RangeTotals {
    /// The values may have changed.
    pub(crate) fn clear(&mut self) {
        self.running.clear();
        self.criteria.clear();
        self.size = 0;
        self.generation = self.generation.wrapping_add(1);
    }

    fn grow(&mut self) {
        self.size += 1;
        if self.size > MAX_SIZE {
            self.clear();
        }
    }
}

/// An index to ask, and to add rows to.
struct Asked {
    start: Start,
    target: EqualTo,
    generation: u32,
}

impl<'a> Model<'a> {
    /// The totals of a range on one sheet, or its first error if the function
    /// has to `stop` there. `None`: read the cells, nothing is known of them.
    pub(crate) fn running_totals(
        &mut self,
        left: &CellReferenceIndex,
        right: &CellReferenceIndex,
        stop: bool,
    ) -> Option<Result<Totals, CalcResult>> {
        // Outside a pass nothing says how long the values hold.
        let state = &mut self.evaluation;
        if !state.in_pass || right.row - left.row + 1 < state.totals.min_rows {
            return None;
        }
        let start = (*left, right.column);
        if let Entry::Vacant(first) = state.totals.running.entry(start) {
            first.insert(Running::default());
            return None;
        }
        let generation = state.totals.generation;
        let mut totals = Totals::default();
        let mut row = left.row;
        while row <= right.row {
            if self.abandoned() {
                break;
            }
            // Another formula, evaluated for one of the cells, may have come
            // further than this one.
            let ranges = &mut self.evaluation.totals;
            if let (true, Some(running)) =
                (ranges.generation == generation, ranges.running.get(&start))
            {
                let known = left.row + running.rows.len() as i32;
                if row < known {
                    let last = right.row.min(known - 1);
                    match running.error {
                        Some(error) if stop && error.row <= last => {
                            ranges.hits += 1;
                            return Some(Err(self.evaluate_cell(error)));
                        }
                        _ => {}
                    }
                    totals = running.rows[(last - left.row) as usize];
                    ranges.hits += (row == left.row) as u32;
                    row = last + 1;
                    continue;
                }
            }
            let mut error = None;
            for column in left.column..=right.column {
                let cell = CellReferenceIndex {
                    sheet: left.sheet,
                    row,
                    column,
                };
                let value = self.evaluate_cell(cell);
                if value.is_error() {
                    if stop {
                        return Some(Err(value));
                    }
                    error = error.or(Some(cell));
                }
                totals.add(&value);
            }
            let settled = self.row_is_settled(left, row, right.column);
            let ranges = &mut self.evaluation.totals;
            if settled && ranges.generation == generation {
                if let Some(running) = ranges.running.get_mut(&start) {
                    if running.rows.len() as i32 == row - left.row {
                        running.rows.push(totals);
                        running.error = running.error.or(error);
                        ranges.grow();
                    }
                }
            }
            row += 1;
        }
        Some(Ok(totals))
    }

    /// Whether every formula reads the same in this row until the end of the
    /// pass (see `is_settled`).
    fn row_is_settled(&self, left: &CellReferenceIndex, row: i32, last_column: i32) -> bool {
        !self.abandoned()
            && (left.column..=last_column).all(|column| {
                self.is_settled(CellReferenceIndex {
                    sheet: left.sheet,
                    row,
                    column,
                })
            })
    }

    /// The index of a criteria range, if there is one to use: the criterion is
    /// a value to equal and another formula asked for this range before.
    fn criteria_index(
        &mut self,
        left: &CellReferenceIndex,
        rows: i32,
        columns: i32,
        criterion: &CalcResult,
    ) -> Option<Asked> {
        let state = &self.evaluation;
        if !state.in_pass || rows < state.totals.min_rows || !(1..=MAX_WIDTH).contains(&columns) {
            return None;
        }
        let target = equality_criterion(criterion, self.locale)?;
        let start = (*left, left.column + columns - 1);
        let ranges = &mut self.evaluation.totals;
        if let Entry::Vacant(first) = ranges.criteria.entry(start) {
            first.insert(CriteriaIndex::default());
            return None;
        }
        Some(Asked {
            start,
            target,
            generation: ranges.generation,
        })
    }

    fn asked_index(&self, asked: &Asked) -> Option<&CriteriaIndex> {
        let ranges = &self.evaluation.totals;
        ranges
            .criteria
            .get(&asked.start)
            .filter(|_| ranges.generation == asked.generation)
    }

    /// Adds the row just read, if it is the next one and its values stay.
    fn add_criteria_row(&mut self, asked: &Asked, row: i32, values: &[CalcResult]) {
        let (left, last_column) = asked.start;
        let is_next = |index: &CriteriaIndex| index.rows == row - left.row;
        if !self.asked_index(asked).is_some_and(is_next)
            || !self.row_is_settled(&left, row, last_column)
        {
            return;
        }
        let ranges = &mut self.evaluation.totals;
        if let Some(index) = ranges.criteria.get_mut(&asked.start) {
            index.push_row(values);
            ranges.grow();
        }
    }

    /// The totals of the cells of a sum range that starts at `sum_left`, in the
    /// places before `end` where the criteria range has the value asked for, or
    /// the first error among them.
    fn matching_totals(
        &mut self,
        asked: &Asked,
        end: u32,
        sum_left: &CellReferenceIndex,
    ) -> Result<Totals, CalcResult> {
        let columns = asked.start.1 - asked.start.0.column + 1;
        let Some(index) = self.asked_index(asked) else {
            return Ok(Totals::default());
        };
        let groups = index.find(&asked.target);
        // The totals of two groups do not add up: the order counts.
        let key = match groups[..] {
            [] => return Ok(Totals::default()),
            [group] => Some((group, *sum_left)),
            _ => None,
        };
        let known = key.and_then(|key| index.totals.get(&key));
        let (mut totals, mut done, cells) = match (key, known) {
            (Some((group, _)), Some(known)) => {
                let count = index.count(group, end);
                let done = known.len().min(count);
                let totals = done.checked_sub(1).map(|last| known[last]);
                (totals.unwrap_or_default(), done, index.groups[group][done..count].to_vec())
            }
            _ => (Totals::default(), 0, index.cells(&groups, end)),
        };
        for position in cells {
            let cell = at(sum_left, position as i32 / columns, position as i32 % columns);
            let value = self.evaluate_cell(cell);
            if value.is_error() {
                return Err(value);
            }
            if self.abandoned() {
                break;
            }
            totals.add(&value);
            done += 1;
            let settled = self.is_settled(cell);
            let ranges = &mut self.evaluation.totals;
            if let (true, true, Some(key)) =
                (settled, ranges.generation == asked.generation, key)
            {
                if let Some(index) = ranges.criteria.get_mut(&asked.start) {
                    let known = index.totals.entry(key).or_default();
                    if known.len() + 1 == done {
                        known.push(totals);
                        ranges.grow();
                    }
                }
            }
        }
        Ok(totals)
    }

    /// Walks so many rows and columns of the ranges in parallel and gives the
    /// totals of the cells of the sum range, which starts at `sum_left`, where
    /// the parallel cell in every range meets its criterion, or the first error
    /// among those cells. Without a sum range `numbers` is how many there are.
    /// `ranges` and `criteria` are parallel (one criterion per range).
    pub(crate) fn totals_if(
        &mut self,
        ranges: &[Range],
        criteria: &[CalcResult],
        sum_left: Option<CellReferenceIndex>,
        rows: i32,
        columns: i32,
    ) -> Result<Totals, CalcResult> {
        let mut totals = Totals::default();
        let asked = self.criteria_index(&ranges[0].left, rows, columns, &criteria[0]);
        // The rows the index covers.
        let known = match asked.as_ref().and_then(|asked| self.asked_index(asked)) {
            Some(index) => index.rows.min(rows),
            None => 0,
        };
        let fn_criteria: Vec<_> = if known < rows || ranges.len() > 1 {
            criteria.iter().map(|criterion| build_criteria(criterion, self.locale)).collect()
        } else {
            Vec::new()
        };
        if let (Some(asked), true) = (&asked, known > 0) {
            self.evaluation.totals.hits += 1;
            let end = (known * columns) as u32;
            match sum_left {
                Some(sum_left) if ranges.len() == 1 => {
                    totals = self.matching_totals(asked, end, &sum_left)?;
                }
                None if ranges.len() == 1 => totals.numbers = self.count_matching(asked, end),
                _ => {
                    'cells: for position in self.matching_cells(asked, end) {
                        let (row, column) = (position as i32 / columns, position as i32 % columns);
                        for (range, fn_criterion) in ranges.iter().zip(&fn_criteria).skip(1) {
                            if !fn_criterion(&self.evaluate_cell(at(&range.left, row, column))) {
                                continue 'cells;
                            }
                        }
                        self.add_match(&mut totals, sum_left, row, column)?;
                    }
                }
            }
        }

        let mut values = Vec::new();
        for row in known..rows {
            values.clear();
            for column in 0..columns {
                let mut is_true = true;
                for (case, (range, fn_criterion)) in ranges.iter().zip(&fn_criteria).enumerate() {
                    // We check if value in range n meets criterion n
                    let value = self.evaluate_cell(at(&range.left, row, column));
                    is_true = fn_criterion(&value);
                    if case == 0 && asked.is_some() {
                        values.push(value);
                    }
                    if !is_true {
                        break;
                    }
                }
                if is_true {
                    self.add_match(&mut totals, sum_left, row, column)?;
                }
            }
            if let Some(asked) = &asked {
                self.add_criteria_row(asked, ranges[0].left.row + row, &values);
            }
        }
        Ok(totals)
    }

    fn add_match(
        &mut self,
        totals: &mut Totals,
        sum_left: Option<CellReferenceIndex>,
        row: i32,
        column: i32,
    ) -> Result<(), CalcResult> {
        let Some(sum_left) = sum_left else {
            totals.numbers += 1.0;
            return Ok(());
        };
        let value = self.evaluate_cell(at(&sum_left, row, column));
        if value.is_error() {
            return Err(value);
        }
        totals.add(&value);
        Ok(())
    }

    /// How many places before `end` have the value asked for.
    fn count_matching(&self, asked: &Asked, end: u32) -> f64 {
        self.asked_index(asked).map_or(0.0, |index| {
            let groups = index.find(&asked.target);
            groups.iter().map(|group| index.count(*group, end)).sum::<usize>() as f64
        })
    }

    /// The places before `end` where the criteria range has the value asked for.
    fn matching_cells(&self, asked: &Asked, end: u32) -> Vec<u32> {
        match self.asked_index(asked) {
            Some(index) => index.cells(&index.find(&asked.target), end),
            None => Vec::new(),
        }
    }
}

/// The cell so many rows down and columns to the right.
fn at(left: &CellReferenceIndex, row: i32, column: i32) -> CellReferenceIndex {
    CellReferenceIndex {
        sheet: left.sheet,
        row: left.row + row,
        column: left.column + column,
    }
}
