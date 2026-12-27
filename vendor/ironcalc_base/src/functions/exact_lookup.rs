//! pureoffice: an index for exact lookups.
//!
//! VLOOKUP, HLOOKUP, MATCH, XLOOKUP and XMATCH each read the whole search
//! vector and compare it value by value, so a column of `n` lookups into `n`
//! rows cost `n²`. Within one pass of the evaluation the same vector holds the
//! same values once every formula in it is evaluated, so the second exact
//! lookup into it builds an index and the following ones only ask that. A
//! vector used once is never indexed: building the index costs more than one
//! search.
//!
//! The index gives what the search gives, down to the differences between the
//! functions (`Equality`). Wildcards and approximate matches still search.

use std::collections::HashMap;

use crate::calc_result::CalcResult;
use crate::expressions::types::CellReferenceIndex;
use crate::model::Model;
use crate::number_format::to_excel_precision;

/// When two values are equal, which depends on the function.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub(crate) enum Equality {
    /// VLOOKUP and HLOOKUP: numbers to 15 digits, an empty cell is 0 and FALSE
    /// but not "", text in lower case and with wildcards.
    Lookup,
    /// MATCH: numbers as they are, an empty cell equals nothing, text as in
    /// `Lookup`.
    Match,
    /// XLOOKUP and XMATCH: numbers to 15 digits, an empty cell is 0, FALSE and
    /// "", text in upper case and without wildcards.
    Exact,
}

impl Equality {
    fn text_key(self, text: &str) -> String {
        match self {
            Equality::Exact => text.to_uppercase(),
            _ => text.to_lowercase(),
        }
    }

    fn number_key(self, value: f64) -> f64 {
        // Short whole numbers have no digits to lose, and are common.
        if self == Equality::Match || (value.fract() == 0.0 && value.abs() < 1e15) {
            value
        } else {
            to_excel_precision(value, 15)
        }
    }

    /// Whether an index can answer for this value: not when it is a pattern.
    fn indexes(self, target: &CalcResult) -> bool {
        match target {
            CalcResult::String(text) => {
                self == Equality::Exact || !text.contains(['*', '?', '~'])
            }
            _ => true,
        }
    }
}

/// Where a value is in the vector: the first and the last position.
#[derive(Clone, Copy, PartialEq, Debug)]
struct Span {
    first: usize,
    last: usize,
}

fn extend(span: &mut Option<Span>, other: Span) {
    *span = Some(match *span {
        Some(s) => Span {
            first: s.first.min(other.first),
            last: s.last.max(other.last),
        },
        None => other,
    });
}

/// Numbers closer than `f64::EPSILON` are equal. This is a little wider, to
/// find the candidates in the sorted list.
const NEAR: f64 = 1e-15;

/// The positions of the values of a vector.
pub(crate) struct ExactIndex {
    equality: Equality,
    /// Sorted, each value once.
    numbers: Vec<(f64, Span)>,
    texts: HashMap<String, Span>,
    no: Option<Span>,
    yes: Option<Span>,
    empty: Option<Span>,
}

impl ExactIndex {
    fn new(equality: Equality, vector: &[CalcResult]) -> ExactIndex {
        let mut index = ExactIndex {
            equality,
            numbers: Vec::new(),
            texts: HashMap::new(),
            no: None,
            yes: None,
            empty: None,
        };
        for (position, value) in vector.iter().enumerate() {
            let at = Span {
                first: position,
                last: position,
            };
            match value {
                CalcResult::Number(value) => {
                    let value = equality.number_key(*value);
                    // Anything else is not even equal to itself.
                    if value.is_finite() {
                        index.numbers.push((value, at));
                    }
                }
                CalcResult::String(text) => {
                    index
                        .texts
                        .entry(equality.text_key(text))
                        .and_modify(|span| span.last = position)
                        .or_insert(at);
                }
                CalcResult::Boolean(false) => extend(&mut index.no, at),
                CalcResult::Boolean(true) => extend(&mut index.yes, at),
                CalcResult::EmptyCell => extend(&mut index.empty, at),
                _ => {}
            }
        }
        // Stable: equal numbers stay in the order of the vector.
        index
            .numbers
            .sort_by(|(a, _), (b, _)| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
        index.numbers.dedup_by(|(b, later), (a, span)| {
            let same = a == b;
            if same {
                span.last = later.last;
            }
            same
        });
        index
    }

    /// The first position that equals `target`, or the last one.
    fn find(&self, target: &CalcResult, last: bool) -> Option<usize> {
        let mut found = None;
        // An empty cell and its counterparts, except in MATCH.
        let blank = match target {
            CalcResult::Number(value) => {
                let value = self.equality.number_key(*value);
                self.near(value, &mut found);
                self.equality != Equality::Match && value.abs() < f64::EPSILON
            }
            CalcResult::String(text) => {
                if let Some(span) = self.texts.get(&self.equality.text_key(text)) {
                    extend(&mut found, *span);
                }
                self.equality == Equality::Exact && text.is_empty()
            }
            CalcResult::Boolean(value) => {
                if let Some(span) = if *value { self.yes } else { self.no } {
                    extend(&mut found, span);
                }
                self.equality != Equality::Match && !value
            }
            CalcResult::EmptyCell => {
                if self.equality != Equality::Match {
                    self.near(0.0, &mut found);
                    for span in [self.texts.get("").copied(), self.no].into_iter().flatten() {
                        extend(&mut found, span);
                    }
                }
                true
            }
            _ => false,
        };
        if let (true, Some(span)) = (blank, self.empty) {
            extend(&mut found, span);
        }
        found.map(|span| if last { span.last } else { span.first })
    }

    fn near(&self, target: f64, found: &mut Option<Span>) {
        let from = self.numbers.partition_point(|(v, _)| *v < target - NEAR);
        for (value, span) in &self.numbers[from..] {
            if *value > target + NEAR {
                break;
            }
            if (target - value).abs() < f64::EPSILON {
                extend(found, *span);
            }
        }
    }

    fn len(&self) -> usize {
        self.numbers.len() + self.texts.len()
    }
}

/// Sheet, first row and column, last row and column.
type Vector = (u32, i32, i32, i32, i32);

enum Entry {
    /// Searched once.
    Once,
    Indexed(ExactIndex),
}

/// The indexes of the current pass.
pub(crate) struct LookupIndexes {
    entries: HashMap<(Vector, Equality), Entry>,
    /// Values in all the indexes.
    size: usize,
    /// Shorter vectors are always searched.
    pub(crate) min_length: usize,
    /// Lookups the last `evaluate()` answered from an index. For tests and
    /// tuning.
    pub(crate) hits: u32,
}

impl Default for LookupIndexes {
    fn default() -> Self {
        LookupIndexes {
            entries: HashMap::new(),
            size: 0,
            min_length: 32,
            hits: 0,
        }
    }
}

/// All the indexes together hold at most this many values, one more vector
/// aside; beyond it they are dropped and built again as they are needed.
const MAX_SIZE: usize = 4_000_000;

impl LookupIndexes {
    /// The values may have changed.
    pub(crate) fn clear(&mut self) {
        self.entries.clear();
        self.size = 0;
    }
}

impl<'a> Model<'a> {
    /// The position in the row or column from `left` to `right` of the first
    /// value equal to `target`, or of the last one. `search` does the same on
    /// the values of the vector; it is used while there is no index.
    pub(crate) fn exact_position(
        &mut self,
        target: &CalcResult,
        left: &CellReferenceIndex,
        right: &CellReferenceIndex,
        equality: Equality,
        last: bool,
        search: impl Fn(&[CalcResult]) -> Option<usize>,
    ) -> Option<usize> {
        let is_column = left.column == right.column;
        let right = &if last {
            *right
        } else {
            self.vector_end(left, right)
        };
        let length = 1 + if is_column {
            right.row - left.row
        } else {
            right.column - left.column
        };
        // Outside a pass nothing says how long the values hold.
        let state = &self.evaluation;
        if !state.in_pass
            || (length.max(0) as usize) < state.lookups.min_length
            || !equality.indexes(target)
        {
            return search(&self.prepare_array(left, right, is_column));
        }
        let key = (
            (left.sheet, left.row, left.column, right.row, right.column),
            equality,
        );
        let entry = state.lookups.entries.get(&key);
        let again = entry.is_some();
        if let (Some(Entry::Indexed(index)), false) = (entry, self.abandoned()) {
            let found = index.find(target, last);
            self.evaluation.lookups.hits += 1;
            return found;
        }
        let vector = self.prepare_array(left, right, is_column);
        if again && self.vector_is_settled(left, right) {
            let index = ExactIndex::new(equality, &vector);
            debug_assert_eq!(index.find(target, last), search(&vector));
            let lookups = &mut self.evaluation.lookups;
            if lookups.size > MAX_SIZE {
                lookups.clear();
            }
            lookups.size += index.len();
            lookups.entries.insert(key, Entry::Indexed(index));
        } else if !again {
            self.evaluation.lookups.entries.insert(key, Entry::Once);
        }
        search(&vector)
    }

    /// Where a search for the first match in a whole row or column can stop:
    /// at the first cell after the used area. Those behind it are as empty.
    fn vector_end(
        &mut self,
        left: &CellReferenceIndex,
        right: &CellReferenceIndex,
    ) -> CellReferenceIndex {
        match self.clip_to_used_area(left.sheet, left.row, left.column, right.row, right.column) {
            Ok((row, column)) => CellReferenceIndex {
                sheet: right.sheet,
                row: (row + 1).min(right.row),
                column: (column + 1).min(right.column),
            },
            Err(_) => *right,
        }
    }

    /// Nothing read now is a value: the pass is starting over or unwinding.
    pub(crate) fn abandoned(&self) -> bool {
        self.evaluation.restart.is_some() || self.evaluation.unwinding
    }

    /// Whether the values just read from the vector are the ones any other
    /// formula reads until the end of the pass: every formula in it, or that
    /// spilled into it, is evaluated. One that is still running reads as a
    /// cycle, which has to be found out by each formula on it. A cell read as
    /// empty stays empty, or the pass starts over.
    fn vector_is_settled(&self, left: &CellReferenceIndex, right: &CellReferenceIndex) -> bool {
        !self.abandoned()
            && (left.row..=right.row).all(|row| {
                (left.column..=right.column).all(|column| {
                    self.is_settled(CellReferenceIndex {
                        sheet: left.sheet,
                        row,
                        column,
                    })
                })
            })
    }
}

/// For the test below: `search` of each function, on its own.
#[cfg(test)]
fn search(
    target: &CalcResult,
    vector: &[CalcResult],
    equality: Equality,
    last: bool,
) -> Option<usize> {
    use super::util::{
        compare_values, from_wildcard_to_regex, result_matches_regex, values_are_equal,
    };
    let pattern = match target {
        CalcResult::String(text) if equality != Equality::Exact => {
            from_wildcard_to_regex(&text.to_lowercase(), true).ok()
        }
        _ => None,
    };
    let equal = |value: &CalcResult| match (&pattern, equality) {
        (Some(pattern), _) => result_matches_regex(value, pattern),
        (None, Equality::Match) => values_are_equal(value, target),
        (None, _) => compare_values(value, target) == 0,
    };
    if last {
        vector.iter().rposition(equal)
    } else {
        vector.iter().position(equal)
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;
    use crate::expressions::token::Error;

    fn values() -> Vec<CalcResult> {
        let mut values: Vec<CalcResult> = [
            0.0,
            -0.0,
            1.0,
            -1.0,
            2.0,
            0.1 + 0.2,
            0.3,
            0.1,
            0.0999999999999999,
            0.1 + f64::EPSILON,
            1.0 + f64::EPSILON,
            1.0 - f64::EPSILON / 2.0,
            1e-16,
            3e-16,
            1e-17,
            -1e-17,
            1e-300,
            0.0123456789012345,
            0.0123456789012346,
            123456789012345.6,
            123456789012345.7,
            1e15,
            1e15 + 1.0,
            9007199254740993.0,
            9007199254740992.0,
            1e300,
            f64::MAX,
            f64::MIN,
            f64::INFINITY,
            f64::NEG_INFINITY,
            f64::NAN,
        ]
        .into_iter()
        .map(CalcResult::Number)
        .collect();
        values.extend(
            [
                "", " ", "a", "A", "abc", "ABC", "ß", "ss", "SS", "ẞ", "ſ", "s", "K", "k", "İ",
                "i̇", "ﬁ", "FI", "Σ", "ς", "σ", "中文", "a.b", "a\\b", "a\nb", "$^[x]", "a-b&c#",
                "0", "TRUE",
            ]
            .into_iter()
            .map(|text| CalcResult::String(text.to_string())),
        );
        values.extend([
            CalcResult::Boolean(true),
            CalcResult::Boolean(false),
            CalcResult::EmptyCell,
            CalcResult::Error {
                error: Error::NA,
                origin: CellReferenceIndex {
                    sheet: 0,
                    row: 1,
                    column: 1,
                },
                message: String::new(),
            },
        ]);
        values
    }

    #[test]
    fn the_index_finds_what_the_search_finds() {
        let values = values();
        // xorshift: no dependency, the same run every time.
        let mut seed = 0x9e37_79b9_7f4a_7c15_u64;
        let mut next = |n: usize| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed % n as u64) as usize
        };
        for round in 0..400 {
            let length = 1 + next(60);
            let vector: Vec<CalcResult> =
                (0..length).map(|_| values[next(values.len())].clone()).collect();
            for equality in [Equality::Lookup, Equality::Match, Equality::Exact] {
                let index = ExactIndex::new(equality, &vector);
                for (n, target) in values.iter().chain([&CalcResult::EmptyArg]).enumerate() {
                    if target.is_error() {
                        continue; // The functions return it.
                    }
                    for last in [false, true] {
                        assert_eq!(
                            index.find(target, last),
                            search(target, &vector, equality, last),
                            "round {round}, {equality:?}, value {n}, last {last}"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn a_pattern_is_searched() {
        for pattern in ["a*", "?", "~*", "a~"] {
            let pattern = CalcResult::String(pattern.to_string());
            assert!(!Equality::Lookup.indexes(&pattern));
            assert!(!Equality::Match.indexes(&pattern));
            assert!(Equality::Exact.indexes(&pattern));
        }
        assert!(Equality::Lookup.indexes(&CalcResult::String("a.b".to_string())));
    }
}
