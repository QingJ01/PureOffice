//! Walks over all the cells of a sheet or a selection that can stop anywhere
//! and go on later: a large sheet takes too long for one frame, so the window
//! does a few milliseconds of it at a time. The workbook must not have changed
//! in between: [`Workbook::content_key`] tells.

use crate::{Stats, Workbook, calc::cell::CellValue};
use std::collections::HashSet;

/// 平均值, 计数 and 求和 of the selection. What a filter or 隐藏 leaves out
/// isn't counted, as in Excel.
pub struct StatsScan { sheet: u32, row: i32, last: i32, column: usize, columns: Vec<i32>, gone: HashSet<i32>, stats: Stats }

impl StatsScan {
    pub fn new(wb: &Workbook) -> Self {
        let sheet = wb.model.get_selected_sheet();
        let (r1, c1, r2, c2) = wb.selection();
        let (ur, uc) = wb.used(sheet);
        let gone = wb.model.get_model().workbook.worksheet(sheet).map(|w| w.rows.iter().filter(|r| r.hidden).map(|r| r.r).collect()).unwrap_or_default();
        StatsScan { sheet, row: r1, last: r2.min(ur), column: 0, columns: (c1..=c2.min(uc)).filter(|&c| !wb.is_hidden(sheet, false, c)).collect(), gone, stats: Stats::default() }
    }

    /// Looks at up to `cells` more. The result, once it has seen them all.
    pub fn step(&mut self, wb: &Workbook, mut cells: usize) -> Option<Stats> {
        while self.row <= self.last && !self.columns.is_empty() {
            if self.column == self.columns.len() || self.gone.contains(&self.row) { (self.row, self.column) = (self.row + 1, 0); continue }
            if cells == 0 { return None }
            cells -= 1;
            let s = &mut self.stats;
            match wb.model.get_model().get_cell_value_by_index(self.sheet, self.row, self.columns[self.column]) {
                Ok(CellValue::Number(n)) => (s.count, s.numbers, s.sum) = (s.count + 1, s.numbers + 1, s.sum + n),
                Ok(CellValue::None) | Err(_) => {}
                Ok(_) => s.count += 1,
            }
            self.column += 1;
        }
        Some(self.stats)
    }
}

/// 查找下一个: the next cell after the active one (row by row, wrapping) that
/// shows or holds the text.
pub struct FindScan { needle: String, sheet: u32, columns: i64, start: i64, seen: i64, all: i64 }

impl FindScan {
    pub fn new(wb: &Workbook, needle: &str) -> Self {
        let sheet = wb.model.get_selected_sheet();
        let (rows, columns) = wb.used(sheet);
        let (_, r, c) = wb.model.get_selected_cell();
        let (columns, all) = (columns as i64, if needle.is_empty() { 0 } else { rows as i64 * columns as i64 });
        FindScan { needle: needle.into(), sheet, columns, start: ((r as i64 - 1) * columns + c as i64 - 1).clamp(0, all.max(1) - 1), seen: 0, all }
    }

    pub fn needle(&self) -> &str { &self.needle }

    /// Looks at up to `cells` more: the cell, or `Some(None)` once it is
    /// clear that there is none.
    pub fn step(&mut self, wb: &Workbook, cells: usize) -> Option<Option<(i32, i32)>> {
        for _ in 0..cells {
            if self.seen == self.all { return Some(None) }
            self.seen += 1;
            let i = (self.start + self.seen) % self.all;
            let (r, c) = ((i / self.columns) as i32 + 1, (i % self.columns) as i32 + 1);
            if wb.model.get_formatted_cell_value(self.sheet, r, c).is_ok_and(|v| v.contains(&self.needle)) || wb.model.get_cell_content(self.sheet, r, c).is_ok_and(|v| v.contains(&self.needle)) { return Some(Some((r, c))) }
        }
        (self.seen == self.all).then_some(None)
    }
}

impl Workbook {
    /// Another number whenever a cell of the sheet, or which of its rows and
    /// columns are hidden, has changed. Cheap enough for every frame.
    pub fn content_key(&self, sheet: u32) -> u64 { self.model.get_model().workbook.worksheet(sheet).map_or(0, |w| w.content_version()) }

    pub fn stats(&self) -> Stats { StatsScan::new(self).step(self, usize::MAX).unwrap_or_default() }

    /// The next cell after the active one whose shown value or content
    /// contains `needle`.
    pub fn find(&self, needle: &str) -> Option<(i32, i32)> { FindScan::new(self, needle).step(self, usize::MAX).flatten() }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn workbook() -> Workbook {
        let mut wb = Workbook::new("scan");
        for r in 1..=40 {
            wb.model.set_user_input(0, r, 1, &r.to_string()).unwrap();
            if r % 3 == 0 { wb.model.set_user_input(0, r, 2, &format!("text {r}")).unwrap(); }
            wb.model.set_user_input(0, r, 4, &format!("=A{r}*2")).unwrap();
        }
        wb
    }

    #[test]
    fn a_scan_in_pieces_ends_where_one_in_a_row_does() {
        let mut wb = workbook();
        wb.set_hidden(0, true, 5, 9, true).unwrap();
        wb.set_hidden(0, false, 4, 4, true).unwrap();
        for (a, b) in [((1, 1), (1_048_576, 16_384)), ((3, 2), (30, 4)), ((7, 1), (7, 4)), ((50, 1), (60, 3)), ((2, 2), (2, 2)), ((1, 4), (40, 4))] {
            wb.select(a, b);
            // The way it was counted before.
            let (mut want, (r1, c1, r2, c2)) = (Stats::default(), wb.selection());
            for r in (r1..=r2.min(40)).filter(|r| !(5..=9).contains(r)) {
                for c in (c1..=c2.min(4)).filter(|c| *c != 4) {
                    match wb.model.get_model().get_cell_value_by_index(0, r, c).unwrap() { CellValue::None => {} CellValue::Number(n) => { want.count += 1; want.numbers += 1; want.sum += n; } _ => want.count += 1 }
                }
            }
            for piece in [1, 2, 7, 1000] {
                let (mut scan, mut steps) = (StatsScan::new(&wb), 1);
                let got = loop { match scan.step(&wb, piece) { Some(s) => break s, None => steps += 1 } };
                assert_eq!((got, wb.stats()), (want, want), "{a:?} to {b:?} by {piece}");
                assert!(steps < 200);
            }
        }
        for (at, needle) in [((1, 1), "text"), ((39, 2), "text"), ((40, 4), "80"), ((40, 4), "=A3*"), ((9, 9), "7"), ((1, 1), "nowhere"), ((1, 1), "")] {
            wb.select(at, at);
            let want = (1..=160).map(|k| ((at.0 - 1) * 4 + at.1 - 1).min(159) + k).map(|i| (i % 160 / 4 + 1, i % 160 % 4 + 1)).find(|&(r, c)| !needle.is_empty() && (wb.model.get_formatted_cell_value(0, r, c).unwrap().contains(needle) || wb.model.get_cell_content(0, r, c).unwrap().contains(needle)));
            for piece in [1, 7, 1000] {
                let mut scan = FindScan::new(&wb, needle);
                let got = loop { if let Some(found) = scan.step(&wb, piece) { break found } };
                assert_eq!((got, wb.find(needle)), (want, want), "{needle} from {at:?} by {piece}");
            }
        }
        assert_eq!(Workbook::new("empty").find("x"), None);
    }

    #[test]
    fn the_content_key_follows_what_a_scan_sees() {
        let mut wb = workbook();
        let mut last = wb.content_key(0);
        assert_eq!(wb.content_key(0), last);
        let mut changed = |wb: &Workbook| { let k = wb.content_key(0); assert_ne!(k, last); last = k; };
        wb.model.set_user_input(0, 40, 1, "7").unwrap();
        changed(&wb);
        wb.model.set_user_input(0, 41, 3, "new").unwrap();
        changed(&wb);
        wb.set_hidden(0, true, 2, 2, true).unwrap();
        changed(&wb);
        wb.set_hidden(0, false, 2, 2, true).unwrap();
        changed(&wb);
        wb.model.insert_rows(0, 3, 1).unwrap();
        changed(&wb);
        // Another sheet that this one reads.
        wb.model.new_sheet().unwrap();
        wb.model.set_user_input(0, 1, 7, "=Sheet2!A1").unwrap();
        changed(&wb);
        wb.model.set_user_input(1, 1, 1, "5").unwrap();
        changed(&wb);
    }
}
