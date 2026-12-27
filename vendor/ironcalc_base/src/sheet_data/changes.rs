//! pureoffice: the list of the cells that changed since the last evaluation, for
//! the next one to run only what depends on them. Kept here, where every write
//! passes, so that none is missed.

/// What a position held.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Was {
    Absent,
    Constant,
    /// A formula with a single value: its index in the formulas of the sheet.
    Formula(i32),
    /// The same, that could spill but has a single value, too: `=INDEX(A:A,2)`
    /// as it was typed.
    Single(i32),
    /// The anchor of an array, or a cell it spilled into.
    Array,
}

impl Was {
    /// The formula, if it has a single value.
    pub(crate) fn formula(self) -> Option<i32> {
        match self {
            Was::Formula(f) | Was::Single(f) => Some(f),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct Change {
    pub(crate) row: i32,
    pub(crate) column: i32,
    /// Before the change. If a position changed more than once the first
    /// record counts.
    pub(crate) was: Was,
}

/// With more changes than this everything is evaluated.
const MAX_CHANGES: usize = 200_000;

/// A copy of the sheet has a copy of the list: its cells, too, have changed so
/// since that evaluation.
#[derive(Clone, Default, Debug)]
pub(crate) struct Changes {
    since: Option<u64>,
    pub(crate) cells: Vec<Change>,
}

impl Changes {
    pub(super) fn new(since: Option<u64>) -> Self {
        Changes {
            since,
            cells: Vec::new(),
        }
    }

    pub(super) fn since(&self) -> Option<u64> {
        self.since
    }

    /// Whether a change of this cell is news.
    #[inline]
    pub(super) fn wanted(&self, row: i32, column: i32) -> bool {
        self.since.is_some()
            && self
                .cells
                .last()
                .is_none_or(|last| (last.row, last.column) != (row, column))
    }

    pub(super) fn push(&mut self, row: i32, column: i32, was: Was) {
        if self.cells.len() < MAX_CHANGES {
            self.cells.push(Change { row, column, was });
        } else {
            *self = Changes::default();
        }
    }
}
