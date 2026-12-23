//! 数据 tools on a rectangle: 自定义排序 (several keys), 分列 and 删除重复项.
//! Rows move as raw input (formulas re-based to their new row) plus cell
//! style, the way the 选择性粘贴 paths do; each tool is one model change the
//! view records as a single history step.

use crate::calc::cell::CellValue;
use crate::calc::types::{ArrayKind, Cell, Style, Worksheet};
use crate::{Workbook, shift_formula};

/// A merged cell is in the way: rows only trade places when their merged
/// cells are alike (Excel asks for the same size), and a covered cell takes
/// no input.
pub const MERGED: &str = "Merged cells are in the way";
/// Cells of an array formula only change together.
pub const ARRAY: &str = "Part of an array formula cannot be changed";

/// One 排序依据: the sheet column (1-based) and its order.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SortKey {
    pub column: i32,
    pub desc: bool,
}

/// How 分列 splits a cell.
#[derive(Clone, Debug, PartialEq)]
pub enum Split {
    /// Any of `chars` separates fields; `merge` treats a run as one; a field
    /// in `"…"` keeps its delimiters (and `""` is a quote). A quote further
    /// into a field is text like any other (5" board).
    Delimited { chars: Vec<char>, merge: bool },
    /// Break before these character positions (ascending, > 0).
    Fixed(Vec<usize>),
}

/// The fields `text` splits into.
pub fn split_text(text: &str, split: &Split) -> Vec<String> {
    match split {
        Split::Delimited { chars, merge } => {
            let mut out = vec![];
            let mut field = String::new();
            let (mut quoted, mut it) = (false, text.chars().peekable());
            let mut starts = true;
            while let Some(c) = it.next() {
                let first = std::mem::replace(&mut starts, false);
                if c == '"' && (quoted || first) {
                    if quoted && it.peek() == Some(&'"') { field.push('"'); it.next(); } else { quoted = !quoted; }
                } else if !quoted && chars.contains(&c) {
                    if !(*merge && first && !out.is_empty()) { out.push(std::mem::take(&mut field)); }
                    starts = true;
                } else {
                    field.push(c);
                }
            }
            out.push(field);
            out
        }
        Split::Fixed(at) => {
            let chars: Vec<char> = text.chars().collect();
            let mut out = vec![];
            let mut start = 0;
            for &b in at.iter().filter(|&&b| b > 0) {
                let b = b.min(chars.len());
                if b <= start { continue }
                out.push(chars[start..b].iter().collect::<String>().trim().to_string());
                start = b;
            }
            out.push(chars[start.min(chars.len())..].iter().collect::<String>().trim().to_string());
            out
        }
    }
}

fn rank(v: &CellValue) -> u8 {
    match v { CellValue::Number(_) => 0, CellValue::String(_) => 1, CellValue::Boolean(_) => 2, CellValue::None => 3 }
}

/// Excel's sort order: numbers < text (case-insensitive) < booleans, blanks
/// last in both directions.
fn compare(a: &CellValue, b: &CellValue, desc: bool) -> std::cmp::Ordering {
    use CellValue::*;
    let o = match (a, b) {
        (Number(x), Number(y)) => x.total_cmp(y),
        (String(x), String(y)) => x.to_lowercase().cmp(&y.to_lowercase()),
        (Boolean(x), Boolean(y)) => x.cmp(y),
        (x, y) => rank(x).cmp(&rank(y)),
    };
    if matches!(a, None) || matches!(b, None) { o } else if desc { o.reverse() } else { o }
}

struct RowData {
    from: i32,
    input: Vec<String>,
    styles: Vec<Style>,
    /// 批注 and hyperlinks go where their row goes.
    notes: Vec<Option<crate::CellComment>>,
    links: Vec<Option<crate::calc::types::Link>>,
}

/// A merged cell as one of its rows sees it: how far up it starts, its first
/// column, how far down it ends, its last column.
type MergedRow = (i32, i32, i32, i32);

/// The merged cells of each of the rows r1..=r2 inside columns c1..=c2.
fn merged_rows(ws: &Worksheet, (r1, c1, r2, c2): (i32, i32, i32, i32)) -> std::collections::HashMap<i32, Vec<MergedRow>> {
    let mut out: std::collections::HashMap<i32, Vec<MergedRow>> = Default::default();
    for m in ws.merged_cells.iter().filter(|m| m.column <= c2 && m.last_column() >= c1) {
        for r in m.row.max(r1)..=m.last_row().min(r2) { out.entry(r).or_default().push((m.row - r, m.column, m.last_row() - r, m.last_column())); }
    }
    out.values_mut().for_each(|row| row.sort_unstable());
    out
}

/// Whether the cell belongs to an array of several cells (its formula or a
/// value it fills in); `cse`: only one entered with Ctrl+Shift+Enter.
fn in_array(ws: &Worksheet, r: i32, c: i32, cse: bool) -> bool {
    let formula = |r, c| matches!(ws.cell(r, c).as_deref(), Some(Cell::ArrayFormula { r: (w, h), kind, .. }) if (*w > 1 || *h > 1) && (!cse || *kind == ArrayKind::Cse));
    match ws.cell(r, c).as_deref() { Some(Cell::SpillCell { a, .. }) => formula(a.0, a.1), _ => formula(r, c) }
}

impl Workbook {
    /// Refuses unless the engine takes input in every one of `cells`. For
    /// cells whose content is to come back later (`restore`), a value a
    /// dynamic array spilled there is no content of theirs either.
    pub(crate) fn takes_input(&self, sheet: u32, cells: impl IntoIterator<Item = (i32, i32)>, restore: bool) -> Result<(), String> {
        let ws = self.model.get_model().workbook.worksheet(sheet)?;
        for (r, c) in cells {
            if ws.is_covered_cell(r, c) { return Err(MERGED.into()) }
            if in_array(ws, r, c, !restore) { return Err(ARRAY.into()) }
        }
        Ok(())
    }

    /// Why `rows` can't go to `seats` (both as in [`Self::write_rows`]; the
    /// seats left over are emptied). Asked before a cell changes: the engine
    /// refuses single cells, which would leave the rows half moved.
    fn check_move(&self, sheet: u32, seats: &[i32], (c1, c2): (i32, i32), rows: &[RowData]) -> Result<(), String> {
        let (Some(&first), Some(&last)) = (seats.first(), seats.last()) else { return Ok(()) };
        let ws = self.model.get_model().workbook.worksheet(sheet)?;
        let merged = merged_rows(ws, (first, c1, last, c2));
        let array = |r: i32| (c1..=c2).any(|c| in_array(ws, r, c, false));
        for (&r, row) in seats.iter().zip(rows).filter(|(r, row)| **r != row.from) {
            if merged.get(&r) != merged.get(&row.from) { return Err(MERGED.into()) }
            if array(r) || array(row.from) { return Err(ARRAY.into()) }
        }
        if seats[rows.len()..].iter().any(|&r| array(r)) { return Err(ARRAY.into()) }
        Ok(())
    }

    fn read_rows(&self, sheet: u32, rows: &[i32], (c1, c2): (i32, i32)) -> Vec<RowData> {
        rows.iter().map(|&r| RowData {
            from: r,
            input: (c1..=c2).map(|c| self.raw_input(sheet, r, c)).collect(),
            styles: (c1..=c2).map(|c| self.model.get_cell_style(sheet, r, c).unwrap_or_default()).collect(),
            notes: (c1..=c2).map(|c| self.comment_at(sheet, r, c).cloned()).collect(),
            links: (c1..=c2).map(|c| self.link_at(sheet, r, c)).collect(),
        }).collect()
    }

    /// What typing reproduces the cell: a formula as written, a constant by
    /// its value (a number in full, not as its date format shows it; text
    /// with `'`, so "001", "5%" or a file's "=1+1" stay text).
    pub(crate) fn raw_input(&self, sheet: u32, r: i32, c: i32) -> String {
        let content = self.model.get_cell_content(sheet, r, c).unwrap_or_default();
        if content.is_empty() || self.has_formula(sheet, r, c) { return content }
        let m = self.model.get_model();
        match m.get_cell_value_by_index(sheet, r, c) {
            Ok(CellValue::Number(n)) => n.to_string(),
            Ok(CellValue::String(t)) if m.get_cell_type(sheet, r, c).is_ok_and(|k| k == crate::calc::types::CellType::Text) => format!("'{t}"),
            _ => content,
        }
    }

    /// Write rows back into the first of `seats` (sheet rows, ascending;
    /// formulas shifted by how far they moved), their notes and links over
    /// all of them, then their styles; the selection is restored. Refuses
    /// before changing anything when they can't all go there.
    fn write_rows(&mut self, sheet: u32, seats: &[i32], c1: i32, rows: &[RowData]) -> Result<(), String> {
        if rows.is_empty() { return Ok(()) }
        let c2 = c1 + rows[0].input.len() as i32 - 1;
        self.check_move(sheet, seats, (c1, c2), rows)?;
        let merged = merged_rows(self.model.get_model().workbook.worksheet(sheet)?, (seats[0], c1, seats[seats.len() - 1], c2));
        // What a file left under a merged cell shows nowhere and stays there.
        let covered = |r: i32, c: i32| merged.get(&r).is_some_and(|row| row.iter().any(|m| (m.1..=m.3).contains(&c) && (m.0, m.1) != (0, c)));
        self.model.pause_evaluation();
        let mut written = Ok(());
        for (&r, row) in seats.iter().zip(rows).filter(|(r, row)| **r != row.from) {
            for (j, v) in row.input.iter().enumerate() {
                let c = c1 + j as i32;
                let v = if v.starts_with('=') { shift_formula(v, r - row.from, 0) } else { v.clone() };
                if !covered(r, c) && v != self.raw_input(sheet, r, c) { written = written.and_then(|_| self.model.set_user_input(sheet, r, c, &v)); }
            }
        }
        self.sync_calc();
        written?;
        self.move_attachments(sheet, seats, c1, rows)?;
        let width = rows[0].styles.len() as i32;
        let keep_sheet = self.model.get_selected_sheet();
        let (_, ar, ac) = self.model.get_selected_cell();
        let keep = self.selection();
        self.model.set_selected_sheet(sheet)?;
        // One paste a run of rows in a row.
        let (mut pasted, mut from) = (Ok(()), 0);
        for run in seats[..rows.len()].chunk_by(|a, b| a + 1 == *b) {
            let styles: Vec<Vec<Style>> = rows[from..from + run.len()].iter().map(|r| r.styles.clone()).collect();
            from += run.len();
            self.select((run[0], c1), (run[run.len() - 1], c1 + width - 1));
            pasted = pasted.and_then(|_| self.model.on_paste_styles(&styles));
        }
        self.model.set_selected_sheet(keep_sheet)?;
        self.select((ar, ac), (if ar == keep.0 { keep.2 } else { keep.0 }, if ac == keep.1 { keep.3 } else { keep.1 }));
        pasted?;
        self.auto_evaluate();
        Ok(())
    }

    /// Notes and links inside rows `seats` of the rows' columns become the
    /// ones `rows` carry, in their new places (read-only notes stay put).
    fn move_attachments(&mut self, sheet: u32, seats: &[i32], c1: i32, rows: &[RowData]) -> Result<(), String> {
        let width = rows[0].input.len() as i32;
        let inside = |r: i32, c: i32| seats.binary_search(&r).is_ok() && (c1..c1 + width).contains(&c);
        if let Some(name) = self.sheet_name(sheet) && !self.comments_locked.contains(&name) {
            let list = self.comments.entry(name.clone()).or_default();
            let before = list.clone();
            list.retain(|n| !inside(n.row, n.column));
            for (&r, row) in seats.iter().zip(rows) {
                for (j, n) in row.notes.iter().enumerate() { if let Some(n) = n { list.push(crate::CellComment { row: r, column: c1 + j as i32, ..n.clone() }); } }
            }
            list.sort_by_key(|n| (n.row, n.column));
            if *list != before { self.comments_dirty.insert(name.clone()); }
            if list.is_empty() { self.comments.remove(&name); }
        }
        let old: Vec<(i32, i32)> = self.model.get_links(sheet)?.keys().copied().filter(|&(r, c)| inside(r, c)).collect();
        for (r, c) in old { self.model.delete_cell_link(sheet, r, c)?; }
        for (&r, row) in seats.iter().zip(rows) {
            for (j, l) in row.links.iter().enumerate() { if let Some(l) = l { self.model.set_cell_link(sheet, r, c1 + j as i32, l.clone(), None)?; } }
        }
        Ok(())
    }

    /// 自定义排序: sort the rows of the rectangle by `keys` in priority
    /// order (stable); `header` keeps the first row in place. Hidden rows
    /// keep theirs too, like Excel, so what a filter leaves out stays out.
    pub fn sort_by_keys(&mut self, sheet: u32, range: (i32, i32, i32, i32), keys: &[SortKey], header: bool) -> Result<(), String> {
        let (r1, c1, r2, c2) = range;
        let r1 = if header { r1 + 1 } else { r1 };
        if keys.is_empty() { return Err("Add at least one sort key".into()) }
        if keys.iter().any(|k| k.column < c1 || k.column > c2) { return Err("A sort key is outside the range".into()) }
        if r2 <= r1 { return Ok(()) }
        if !self.range_editable(sheet, (r1, c1, r2, c2)) { return Err(crate::protection::LOCKED.into()) }
        let m = self.model.get_model();
        let seats: Vec<i32> = (r1..=r2).filter(|&r| !m.is_row_hidden(sheet, r).unwrap_or(false)).collect();
        let mut rows: Vec<(Vec<CellValue>, RowData)> = self.read_rows(sheet, &seats, (c1, c2)).into_iter()
            .map(|row| (keys.iter().map(|k| m.get_cell_value_by_index(sheet, row.from, k.column).unwrap_or(CellValue::None)).collect(), row))
            .collect();
        rows.sort_by(|a, b| keys.iter().enumerate().map(|(i, k)| compare(&a.0[i], &b.0[i], k.desc)).find(|o| o.is_ne()).unwrap_or(std::cmp::Ordering::Equal));
        let rows: Vec<RowData> = rows.into_iter().map(|r| r.1).collect();
        self.write_rows(sheet, &seats, c1, &rows)
    }

    /// What 分列 splits in a cell: its text without the `'` typed to keep it
    /// text (that marks the input, it isn't data); `None` for an empty cell
    /// or a formula.
    pub fn split_source(&self, sheet: u32, r: i32, c: i32) -> Option<String> {
        let content = self.model.get_cell_content(sheet, r, c).ok()?;
        if content.is_empty() || self.has_formula(sheet, r, c) { return None }
        match self.model.get_model().get_cell_value_by_index(sheet, r, c) {
            Ok(CellValue::String(s)) => Some(s),
            _ => Some(content),
        }
    }

    /// Whether 分列 would replace something to the right of `column`: what
    /// each row really splits into counts, not only the widest one.
    pub fn split_overwrites(&self, sheet: u32, column: i32, (r1, r2): (i32, i32), split: &Split) -> bool {
        let Ok(ws) = self.model.get_model().workbook.worksheet(sheet) else { return false };
        // From the data there: most rows of a long column have none. Cells come row by row.
        let mut row = (0, 0);
        ws.sheet_data.cells().any(|(r, c, cell)| {
            if c <= column || !(r1..=r2).contains(&r) || matches!(*cell, Cell::EmptyCell { .. }) { return false }
            if row.0 != r { row = (r, self.split_source(sheet, r, column).map_or(0, |t| split_text(&t, split).len() as i32)); }
            c < column + row.1 && self.model.get_cell_content(sheet, r, c).is_ok_and(|v| !v.is_empty())
        })
    }

    /// 分列: split column `column` of rows r1..=r2 into the columns from
    /// `column` on; returns the most fields any row produced.
    pub fn text_to_columns(&mut self, sheet: u32, column: i32, (r1, r2): (i32, i32), split: &Split) -> Result<usize, String> {
        let rows: Vec<(i32, Vec<String>)> = (r1..=r2).filter_map(|r| Some((r, split_text(&self.split_source(sheet, r, column)?, split)))).collect();
        let widest = rows.iter().map(|r| r.1.len()).max().unwrap_or(0);
        if widest as i32 + column - 1 > 16_384 { return Err("The split fields run past the last column".into()) }
        // Every cell the fields land in, not just the selection, must be editable.
        if rows.iter().any(|(r, f)| !self.range_editable(sheet, (*r, column, *r, column + f.len().max(1) as i32 - 1))) { return Err(crate::protection::LOCKED.into()) }
        // … and take input.
        self.takes_input(sheet, rows.iter().flat_map(|(r, f)| (0..f.len() as i32).map(move |j| (*r, column + j))), false)?;
        self.model.pause_evaluation();
        let mut written = Ok(());
        for (r, fields) in &rows {
            for (j, v) in fields.iter().enumerate() {
                written = written.and_then(|_| self.model.set_user_input(sheet, *r, column + j as i32, &crate::csv::cell_input(v)));
            }
        }
        self.auto_evaluate();
        written.map(|_| widest)
    }

    /// 删除重复项: keep the first row of each distinct key (the displayed
    /// values of `columns`, case-insensitive) and close the gaps inside the
    /// rectangle; the freed bottom rows are emptied. Returns (removed, kept).
    pub fn remove_duplicates(&mut self, sheet: u32, range: (i32, i32, i32, i32), columns: &[i32], header: bool) -> Result<(usize, usize), String> {
        let (r1, c1, r2, c2) = range;
        let r1 = if header { r1 + 1 } else { r1 };
        if columns.is_empty() { return Err("Choose at least one column".into()) }
        if columns.iter().any(|&c| c < c1 || c > c2) { return Err("A column is outside the range".into()) }
        if r2 < r1 { return Ok((0, 0)) }
        if !self.range_editable(sheet, (r1, c1, r2, c2)) { return Err(crate::protection::LOCKED.into()) }
        let mut seen = std::collections::HashSet::new();
        let seats: Vec<i32> = (r1..=r2).collect();
        let rows = self.read_rows(sheet, &seats, (c1, c2));
        let total = rows.len();
        let kept: Vec<RowData> = rows.into_iter().filter(|row| {
            let key: Vec<String> = columns.iter().map(|&c| self.model.get_formatted_cell_value(sheet, row.from, c).unwrap_or_default().to_lowercase()).collect();
            seen.insert(key)
        }).collect();
        let removed = total - kept.len();
        if removed == 0 { return Ok((0, kept.len())) }
        let filtered = self.filter_excluded(sheet);
        self.write_rows(sheet, &seats, c1, &kept)?;
        let area = crate::calc::expressions::types::Area { sheet, row: r1 + kept.len() as i32, column: c1, width: c2 - c1 + 1, height: removed as i32 };
        self.model.range_clear_contents(&area)?;
        self.auto_evaluate();
        // The records moved up: filters hide the ones they leave out where they are now.
        if let Some(f) = self.sheet_name(sheet).and_then(|n| self.x.sheets.get_mut(&n)?.adv_filter.as_mut()) && f.list.1 <= c2 && c1 <= f.list.3 {
            let moved: Vec<i32> = seats.iter().zip(&kept).filter(|(_, k)| f.out.contains(&k.from)).map(|(&r, _)| r).collect();
            f.out.retain(|r| !(r1..=r2).contains(r));
            f.out.extend(moved);
        }
        self.refilter(sheet, (r1, r2), &filtered)?;
        Ok((removed, kept.len()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::history::WorkbookHistory;

    #[test]
    fn raw_input_keeps_constants_by_value() {
        let mut w = Workbook::new("raw");
        // A date with a time the format hides, text that looks like a number.
        w.model.set_user_input(0, 1, 1, "45292.5").unwrap();
        w.model.update_range_style(&crate::calc::expressions::types::Area { sheet: 0, row: 1, column: 1, width: 1, height: 1 }, "num_fmt", "yyyy-mm-dd").unwrap();
        w.model.set_user_input(0, 2, 1, "'001").unwrap();
        w.model.set_user_input(0, 3, 1, "=A1+1").unwrap();
        w.model.set_user_input(0, 4, 1, "45000").unwrap();
        w.model.evaluate();
        assert_eq!(w.model.get_cell_content(0, 1, 1).unwrap(), "2024-01-01");
        assert_eq!((w.raw_input(0, 1, 1), w.raw_input(0, 2, 1), w.raw_input(0, 3, 1)), ("45292.5".into(), "'001".into(), "=A1+1".into()));
        // Sorting moves the date with its time.
        w.sort_by_keys(0, (1, 1, 4, 1), &[SortKey { column: 1, desc: false }], false).unwrap();
        let values: Vec<_> = (1..=4).map(|r| w.model.get_model().get_cell_value_by_index(0, r, 1).unwrap()).collect();
        assert!(values.contains(&CellValue::Number(45292.5)), "{values:?}");
        assert!(values.contains(&CellValue::String("001".into())), "{values:?}");
    }
    use pureoffice_opc::FileKind;

    fn cell(w: &Workbook, r: i32, c: i32) -> String { w.model.get_formatted_cell_value(0, r, c).unwrap() }

    fn table() -> Workbook {
        let mut w = Workbook::new("tools");
        w.fill(0, &[
            vec!["城市".into(), "销量".into(), "季度".into()],
            vec!["上海".into(), "5".into(), "Q2".into()],
            vec!["北京".into(), "7".into(), "Q1".into()],
            vec!["上海".into(), "3".into(), "Q1".into()],
            vec!["北京".into(), "7".into(), "Q1".into()],
        ]).unwrap();
        w
    }

    #[test]
    fn notes_and_links_move_with_sorted_and_deduplicated_rows() {
        use crate::calc::types::Link;
        let mut w = table();
        let link = |t: &str| Link::External { target: t.into(), tooltip: None };
        // 上海/5 has a note and a link; 北京/7 (row 3) a link.
        w.set_comment(0, 2, 1, "Ann", "VIP 客户").unwrap();
        w.set_link(0, (2, 2, 2, 2), link("https://a.example"), None).unwrap();
        w.set_link(0, (3, 1, 3, 1), link("https://b.example"), None).unwrap();
        w.comments_dirty.clear();
        w.sort_by_keys(0, (1, 1, 5, 3), &[SortKey { column: 2, desc: false }], true).unwrap();
        // Order by 销量: 上海/3, 上海/5, 北京/7, 北京/7.
        assert_eq!((cell(&w, 3, 1), cell(&w, 3, 2)), ("上海".into(), "5".into()));
        assert_eq!(w.comment_cells(0), [(3, 1)]);
        assert_eq!(w.comment_at(0, 3, 1).unwrap().text, "VIP 客户");
        assert!(w.comments_dirty.contains("Sheet1"));
        assert_eq!(w.link_at(0, 3, 2), Some(link("https://a.example")));
        assert_eq!(w.link_at(0, 4, 1), Some(link("https://b.example")));
        assert_eq!(w.link_at(0, 2, 2), None);
        // Duplicates removed: the second 北京/7 row goes with its link.
        w.set_link(0, (5, 3, 5, 3), link("https://dup.example"), None).unwrap();
        assert_eq!(w.remove_duplicates(0, (1, 1, 5, 3), &[1, 2], true).unwrap(), (1, 3));
        assert_eq!(w.link_at(0, 5, 3), None);
        assert_eq!(w.link_at(0, 4, 1), Some(link("https://b.example")));
        assert_eq!(w.comment_cells(0), [(3, 1)]);
    }

    /// Everything a refused tool must leave alone.
    fn state(w: &Workbook) -> (Vec<String>, Vec<bool>, Vec<(i32, i32)>, Vec<(i32, i32)>, (i32, i32, i32, i32), usize) {
        let cells = || (1..=8).flat_map(|r| (1..=5).map(move |c| (r, c)));
        let mut links: Vec<_> = w.model.get_links(0).unwrap().keys().copied().collect();
        links.sort_unstable();
        (cells().map(|(r, c)| format!("{}|{}", w.model.get_cell_content(0, r, c).unwrap(), cell(w, r, c))).collect(),
         cells().map(|(r, c)| w.model.get_cell_style(0, r, c).unwrap().font.b).collect(),
         w.comment_cells(0), links, w.selection(), w.model.get_merged_cells(0).unwrap().len())
    }

    #[test]
    fn rows_with_unlike_merged_cells_are_refused_whole() {
        use crate::calc::expressions::types::Area;
        use crate::calc::types::Link;
        let area = |row, column, width, height| Area { sheet: 0, row, column, width, height };
        let mut w = Workbook::new("merged");
        w.fill(0, &[vec!["2".into(), "标题".into(), String::new()], vec!["1".into(), "乙".into(), "不能丢".into()]]).unwrap();
        w.model.merge_cells(&area(1, 2, 2, 1)).unwrap();
        w.model.update_range_style(&area(2, 3, 1, 1), "font.b", "true").unwrap();
        w.set_comment(0, 2, 3, "Ann", "看这里").unwrap();
        w.set_link(0, (2, 2, 2, 2), Link::External { target: "https://a.example".into(), tooltip: None }, None).unwrap();
        w.select((2, 1), (2, 1));
        let key = [SortKey { column: 1, desc: false }];
        let before = state(&w);
        assert_eq!(w.sort_by_keys(0, (1, 1, 2, 3), &key, false), Err(MERGED.into()));
        assert_eq!(state(&w), before);
        // Later edits still calculate.
        w.model.set_user_input(0, 5, 1, "=A1+A2").unwrap();
        assert_eq!(cell(&w, 5, 1), "3");
        w.model.set_user_input(0, 5, 1, "").unwrap();
        // Already in order: nothing moves, nothing to refuse.
        w.sort_by_keys(0, (1, 1, 2, 3), &[SortKey { column: 1, desc: true }], false).unwrap();
        assert_eq!(state(&w).0, before.0);
        // The same merged cells in both rows: they trade places.
        w.model.set_user_input(0, 2, 3, "").unwrap();
        w.model.merge_cells(&area(2, 2, 2, 1)).unwrap();
        w.sort_by_keys(0, (1, 1, 2, 3), &key, false).unwrap();
        assert_eq!([(1, 1), (1, 2), (2, 1), (2, 2)].map(|(r, c)| cell(&w, r, c)), ["1", "乙", "2", "标题"]);
        // A merged cell over several rows can't be pulled apart either.
        let mut w = Workbook::new("tall");
        w.fill(0, &[vec!["甲".into(), "3".into()], vec![String::new(), "1".into()], vec!["丙".into(), "2".into()]]).unwrap();
        w.model.merge_cells(&area(1, 1, 1, 2)).unwrap();
        let before = state(&w);
        assert_eq!(w.sort_by_keys(0, (1, 1, 3, 2), &[SortKey { column: 2, desc: false }], false), Err(MERGED.into()));
        assert_eq!(state(&w), before);
    }

    #[test]
    fn duplicates_and_splits_stop_before_merged_and_array_cells() {
        use crate::calc::expressions::types::Area;
        let area = |row, column, width, height| Area { sheet: 0, row, column, width, height };
        // Row 5 would move up onto the merged cell of row 4.
        let mut w = Workbook::new("dup");
        w.fill(0, &[vec!["城市".into(), "销量".into(), "季度".into()], vec!["上海".into(), "5".into(), "Q2".into()], vec!["上海".into(), "5".into(), "Q2".into()], vec!["合计".into(), "12".into(), String::new()], vec!["北京".into(), "7".into(), "不能丢".into()]]).unwrap();
        w.model.merge_cells(&area(4, 2, 2, 1)).unwrap();
        let before = state(&w);
        assert_eq!(w.remove_duplicates(0, (1, 1, 5, 3), &[1, 2], true), Err(MERGED.into()));
        assert_eq!(state(&w), before);
        // 分列 into a merged cell and into an array.
        let split = Split::Delimited { chars: vec![','], merge: false };
        for array in [false, true] {
            let mut w = Workbook::new("split");
            w.fill(0, &[vec!["甲,乙".into()], vec!["丙,丁".into()]]).unwrap();
            if array { w.model.set_user_array_formula(0, 1, 2, 1, 2, "={5;6}").unwrap(); } else { w.model.merge_cells(&area(2, 1, 2, 1)).unwrap(); }
            let before = state(&w);
            assert_eq!(w.text_to_columns(0, 1, (1, 2), &split), Err(if array { ARRAY } else { MERGED }.into()));
            assert_eq!(state(&w), before);
        }
        // An array inside the rows: neither sorted nor cleared away.
        for dynamic in [false, true] {
            let mut w = Workbook::new("array");
            w.fill(0, &[vec!["3".into()], vec!["1".into()], vec!["1".into()]]).unwrap();
            if dynamic { w.model.set_user_input(0, 1, 2, "=SEQUENCE(3)").unwrap(); } else { w.model.set_user_array_formula(0, 1, 2, 1, 3, "={7;8;9}").unwrap(); }
            w.model.evaluate();
            let before = state(&w);
            assert_eq!(w.sort_by_keys(0, (1, 1, 3, 2), &[SortKey { column: 1, desc: false }], false), Err(ARRAY.into()));
            assert_eq!(w.remove_duplicates(0, (1, 1, 3, 2), &[1], false), Err(ARRAY.into()));
            assert_eq!(state(&w), before);
            // Beside it is fine.
            w.sort_by_keys(0, (1, 1, 3, 1), &[SortKey { column: 1, desc: false }], false).unwrap();
            assert_eq!((cell(&w, 1, 1), cell(&w, 3, 1), cell(&w, 3, 2)), ("1".into(), "3".into(), before.0[11].split('|').nth(1).unwrap().to_string()));
        }
    }

    #[test]
    fn multi_key_sort_keeps_header_moves_styles_and_rebases_formulas() {
        let mut w = table();
        w.model.set_user_input(0, 2, 4, "=B2*2").unwrap();
        w.model.update_range_style(&crate::calc::expressions::types::Area { sheet: 0, row: 4, column: 1, width: 1, height: 1 }, "font.b", "true").unwrap();
        w.model.evaluate();
        w.select((3, 3), (3, 3));
        let mut history = WorkbookHistory::new(&w);
        w.sort_by_keys(0, (1, 1, 5, 4), &[SortKey { column: 1, desc: false }, SortKey { column: 2, desc: true }], true).unwrap();
        assert!(history.record(&w));
        assert_eq!(cell(&w, 1, 1), "城市");
        let order: Vec<_> = (2..=5).map(|r| (cell(&w, r, 1), cell(&w, r, 2))).collect();
        assert_eq!(order, [("上海", "5"), ("上海", "3"), ("北京", "7"), ("北京", "7")].map(|(a, b)| (a.to_string(), b.to_string())));
        // The bold 上海/3 row kept its style; the formula follows its row.
        assert!(w.model.get_cell_style(0, 3, 1).unwrap().font.b);
        assert!(!w.model.get_cell_style(0, 4, 1).unwrap().font.b);
        assert_eq!(w.model.get_cell_content(0, 2, 4).unwrap(), "=B2*2");
        assert_eq!(cell(&w, 2, 4), "10");
        w.sort_by_keys(0, (1, 1, 5, 4), &[SortKey { column: 2, desc: false }], true).unwrap();
        assert_eq!(w.model.get_cell_content(0, 3, 4).unwrap(), "=B3*2");
        assert_eq!(cell(&w, 3, 4), "10");
        assert!(w.model.get_cell_style(0, 2, 1).unwrap().font.b);
        assert_eq!(w.selection(), (3, 3, 3, 3));
        assert!(history.record(&w));
        assert!(history.undo(&mut w).unwrap());
        assert!(history.undo(&mut w).unwrap());
        assert_eq!((cell(&w, 3, 1), cell(&w, 3, 2)), ("北京".into(), "7".into()));
        assert!(w.model.get_cell_style(0, 4, 1).unwrap().font.b);
        let back = Workbook::open(&w.save(FileKind::Xlsx).unwrap(), FileKind::Xlsx, "tools").unwrap();
        assert_eq!(cell(&back, 3, 1), "北京");
        assert!(w.sort_by_keys(0, (1, 1, 5, 3), &[SortKey { column: 9, desc: false }], true).is_err());
    }

    /// A table column may be called like a cell: rows that move keep naming it.
    #[test]
    fn moved_rows_keep_the_columns_of_structured_references() {
        let mut w = Workbook::new("structured");
        w.fill(0, &[vec!["A1".into(), "A2".into()], vec!["1".into(), "10".into()], vec!["2".into(), "20".into()]]).unwrap();
        w.create_table(0, (1, 1, 3, 2), true, "TableStyleMedium2", "Table", "Column").unwrap();
        for (r, key) in [(1, "2"), (2, "3"), (3, "1"), (4, "1")] {
            w.model.set_user_input(0, r, 5, key).unwrap();
            w.model.set_user_input(0, r, 6, "=SUM(Table1[A1])").unwrap();
            w.model.set_user_input(0, r, 7, &format!("=E{r}*10")).unwrap();
        }
        w.model.evaluate();
        let shown = |w: &Workbook, r: i32| (w.model.get_cell_content(0, r, 6).unwrap(), cell(w, r, 6), w.model.get_cell_content(0, r, 7).unwrap(), cell(w, r, 7));
        let row = |r: i32, key: i32| ("=SUM(Table1[A1])".to_string(), "3".to_string(), format!("=E{r}*10"), (key * 10).to_string());
        w.sort_by_keys(0, (1, 5, 4, 7), &[SortKey { column: 5, desc: false }], false).unwrap();
        assert_eq!((1..=4).map(|r| shown(&w, r)).collect::<Vec<_>>(), [row(1, 1), row(2, 1), row(3, 2), row(4, 3)]);
        assert_eq!(w.remove_duplicates(0, (1, 5, 4, 7), &[5], false).unwrap().0, 1);
        assert_eq!((1..=3).map(|r| shown(&w, r)).collect::<Vec<_>>(), [row(1, 1), row(2, 2), row(3, 3)]);
    }

    #[test]
    fn delimited_and_fixed_width_splits() {
        let d = |s: &str, merge| split_text(s, &Split::Delimited { chars: vec![',', ' '], merge });
        assert_eq!(d("a,b,,c", false), vec!["a", "b", "", "c"]);
        assert_eq!(d("a,  b", true), vec!["a", "b"]);
        assert_eq!(d("\"x, y\",\"q\"\"t\"", false), vec!["x, y", "q\"t"]);
        // Only a quote that begins a field encloses it.
        let c = |s: &str, merge| split_text(s, &Split::Delimited { chars: vec![','], merge });
        assert_eq!(c("5\" board,red", false), vec!["5\" board", "red"]);
        assert_eq!(c("a\"\"b,6\",\"7\" x,y\"", false), vec!["a\"\"b", "6\"", "7 x", "y\""]);
        assert_eq!(c("\"5\"\" board, long\",,\"\",\"\"\"\"", false), vec!["5\" board, long", "", "", "\""]);
        assert_eq!(c(",,\"a,b\",,,2\",3", true), vec!["", "a,b", "2\"", "3"]);
        assert_eq!(split_text("2024年06月", &Split::Fixed(vec![4, 5, 7])), vec!["2024", "年", "06", "月"]);
        assert_eq!(split_text("ab", &Split::Fixed(vec![4])), vec!["ab", ""]);
    }

    /// Each row's own fields decide, wherever in the column it is.
    #[test]
    fn splits_that_replace_data_are_found_in_every_row() {
        let split = Split::Delimited { chars: vec![','], merge: false };
        for last in [7, 6000] {
            let mut w = Workbook::new("over");
            w.model.set_user_input(0, 1, 1, "a").unwrap();
            w.model.set_user_input(0, last, 1, "left,right").unwrap();
            w.model.set_user_input(0, last, 3, "beside").unwrap();
            assert!(!w.split_overwrites(0, 1, (1, last), &split), "C{last} is out of reach");
            w.model.set_user_input(0, 1, 2, "kept").unwrap();
            assert!(!w.split_overwrites(0, 1, (1, last), &split), "row 1 stays one field");
            w.model.set_user_input(0, last, 2, "important").unwrap();
            assert!(w.split_overwrites(0, 1, (1, last), &split), "B{last}");
            assert!(!w.split_overwrites(0, 1, (1, last - 1), &split) && !w.split_overwrites(0, 1, (1, last), &Split::Delimited { chars: vec![';'], merge: false }));
            // A formula stays unsplit; an empty field replaces what is there too.
            w.model.set_user_input(0, last, 1, "=\"a,b\"").unwrap();
            assert!(!w.split_overwrites(0, 1, (1, last), &split));
            w.model.set_user_input(0, last, 1, "ab").unwrap();
            assert!(w.split_overwrites(0, 1, (1, last), &Split::Fixed(vec![4])));
        }
    }

    #[test]
    fn text_to_columns_writes_fields_as_typed_values_in_one_step() {
        let mut w = Workbook::new("split");
        w.model.set_user_input(0, 1, 1, "张三,001,12").unwrap();
        w.model.set_user_input(0, 2, 1, "李四,002").unwrap();
        w.model.set_user_input(0, 3, 1, "=1+1").unwrap();
        let mut history = WorkbookHistory::new(&w);
        let n = w.text_to_columns(0, 1, (1, 3), &Split::Delimited { chars: vec![','], merge: false }).unwrap();
        assert!(history.record(&w));
        assert_eq!(n, 3);
        assert_eq!((cell(&w, 1, 1), cell(&w, 1, 2), cell(&w, 1, 3)), ("张三".into(), "001".into(), "12".into()));
        assert_eq!(cell(&w, 2, 2), "002");
        assert_eq!(w.model.get_cell_content(0, 3, 1).unwrap(), "=1+1");
        // A typed `'` keeps text text; it is not part of the first field.
        w.model.set_user_input(0, 5, 1, "'001,002").unwrap();
        w.model.set_user_input(0, 6, 1, "'0012345").unwrap();
        w.text_to_columns(0, 1, (5, 5), &Split::Delimited { chars: vec![','], merge: false }).unwrap();
        assert_eq!((w.model.get_cell_content(0, 5, 1).unwrap(), cell(&w, 5, 1), cell(&w, 5, 2)), ("'001".into(), "001".into(), "002".into()));
        w.text_to_columns(0, 1, (6, 6), &Split::Fixed(vec![3])).unwrap();
        assert_eq!((cell(&w, 6, 1), cell(&w, 6, 2)), ("001".into(), "2345".into()));
        assert!(history.undo(&mut w).unwrap());
        assert_eq!(cell(&w, 1, 1), "张三,001,12");
        assert_eq!(cell(&w, 1, 2), "");
    }

    /// `wb` through a file, its text cells no longer marked with `'`.
    fn unquoted(wb: &Workbook) -> Workbook {
        let mut pkg = pureoffice_opc::Package::read(&wb.save(FileKind::Xlsx).unwrap()).unwrap();
        let xml = pkg.text("xl/styles.xml").unwrap();
        assert!(xml.contains("quotePrefix=\"1\""), "{xml}");
        pkg.put("xl/styles.xml", xml.replace("quotePrefix=\"1\"", ""), None);
        Workbook::open(&pkg.write(), FileKind::Xlsx, "tools").unwrap()
    }

    #[test]
    fn text_that_looks_like_a_formula_stays_text() {
        let mut w = table();
        for (r, t) in [(2, "'=1+1"), (3, "'=B3"), (4, "'001"), (5, "'=1+1")] { w.model.set_user_input(0, r, 1, t).unwrap(); }
        w.model.set_user_input(0, 2, 4, "=B2*2").unwrap();
        w.model.evaluate();
        let mut w = unquoted(&w);
        assert_eq!((w.model.get_cell_content(0, 2, 1).unwrap(), w.has_formula(0, 2, 1), w.has_formula(0, 2, 4)), ("=1+1".into(), false, true));
        let column = |w: &Workbook| (2..=5).map(|r| {
            assert!(!w.has_formula(0, r, 1), "row {r}");
            match w.model.get_model().get_cell_value_by_index(0, r, 1).unwrap() { CellValue::String(s) => s, v => format!("{v:?}") }
        }).collect::<Vec<_>>();
        w.sort_by_keys(0, (1, 1, 5, 4), &[SortKey { column: 2, desc: false }], true).unwrap();
        assert_eq!(column(&w), ["001", "=1+1", "=B3", "=1+1"]);
        assert_eq!((w.model.get_cell_content(0, 3, 4).unwrap(), cell(&w, 3, 4)), ("=B3*2".into(), "10".into()));
        // To .xls and back, too.
        assert_eq!(column(&Workbook::open(&w.save(FileKind::Xls).unwrap(), FileKind::Xls, "tools").unwrap()), column(&w));
        assert_eq!(w.remove_duplicates(0, (1, 1, 5, 4), &[1], true).unwrap(), (1, 3));
        assert_eq!(column(&w)[..3], ["001", "=1+1", "=B3"]);
        w.text_to_columns(0, 1, (3, 3), &Split::Delimited { chars: vec!['+'], merge: false }).unwrap();
        assert_eq!((column(&w)[1].as_str(), cell(&w, 3, 2)), ("=1", "1".into()));
    }

    #[test]
    fn sorting_and_deduplicating_keep_filters_right() {
        use std::collections::HashSet;
        let hidden = |w: &Workbook| (1..=8).filter(|&r| w.model.get_model().is_row_hidden(0, r).unwrap()).collect::<Vec<_>>();
        let names = |w: &Workbook| (2..=5).map(|r| cell(w, r, 1) + &cell(w, r, 2)).collect::<Vec<_>>();
        let mut w = table();
        w.model.set_selected_cell(2, 1).unwrap();
        w.toggle_filter().unwrap();
        w.filter_values(1, Some(HashSet::from(["上海".to_string()]))).unwrap();
        w.set_comment(0, 2, 1, "Ann", "VIP").unwrap();
        w.model.update_range_style(&crate::calc::expressions::types::Area { sheet: 0, row: 2, column: 1, width: 1, height: 1 }, "font.b", "true").unwrap();
        assert_eq!(hidden(&w), [3, 5]);
        // Only what shows is sorted, notes and formats along.
        w.sort_by_keys(0, (1, 1, 5, 3), &[SortKey { column: 2, desc: false }], true).unwrap();
        assert_eq!((names(&w), hidden(&w)), (["上海3", "北京7", "上海5", "北京7"].map(String::from).to_vec(), vec![3, 5]));
        assert_eq!((w.comment_cells(0), w.model.get_cell_style(0, 4, 1).unwrap().font.b, w.model.get_cell_style(0, 2, 1).unwrap().font.b), (vec![(4, 1)], true, false));
        // So does the filter button's own sort.
        w.sort_filter_col(2, true).unwrap();
        assert_eq!((names(&w), hidden(&w), w.comment_cells(0)), (["上海5", "北京7", "上海3", "北京7"].map(String::from).to_vec(), vec![3, 5], vec![(2, 1)]));
        // Records that move up are hidden or shown for what they hold.
        assert_eq!(w.remove_duplicates(0, (1, 1, 5, 3), &[3], true).unwrap(), (2, 2));
        assert_eq!((names(&w)[..2].to_vec(), hidden(&w)), (["上海5", "北京7"].map(String::from).to_vec(), vec![3, 4, 5]));
        w.clear_filter().unwrap();
        assert!(hidden(&w).is_empty());

        // An in-place 高级筛选: 销量 >= 5, and a record above a hidden one goes.
        let mut w = Workbook::new("adv");
        w.fill(0, &["n k", "9 a", "9 a", "1 b", "7 c"].map(|l| l.split(' ').map(String::from).collect::<Vec<_>>())).unwrap();
        w.model.set_user_input(0, 1, 5, "n").unwrap();
        w.model.set_user_input(0, 2, 5, ">=5").unwrap();
        w.model.evaluate();
        w.advanced_filter(0, (1, 1, 5, 2), (0, (1, 5, 2, 5)), None, false).unwrap();
        assert_eq!(hidden(&w), [4]);
        assert_eq!(w.remove_duplicates(0, (1, 1, 5, 2), &[1, 2], true).unwrap(), (1, 3));
        assert_eq!((cell(&w, 3, 2), cell(&w, 4, 2), hidden(&w)), ("b".into(), "c".into(), vec![3]));
    }

    #[test]
    fn remove_duplicates_keeps_first_rows_and_clears_the_tail() {
        let mut w = table();
        let mut history = WorkbookHistory::new(&w);
        assert_eq!(w.remove_duplicates(0, (1, 1, 5, 3), &[1, 2, 3], true).unwrap(), (1, 3));
        assert!(history.record(&w));
        assert_eq!((2..=4).map(|r| cell(&w, r, 1)).collect::<Vec<_>>(), vec!["上海", "北京", "上海"]);
        assert_eq!(cell(&w, 5, 1), "");
        assert_eq!(w.remove_duplicates(0, (1, 1, 5, 3), &[1], true).unwrap(), (1, 3));
        assert_eq!(cell(&w, 4, 1), "");
        assert!(history.undo(&mut w).unwrap());
        assert_eq!(cell(&w, 5, 1), "北京");
        assert_eq!(w.remove_duplicates(0, (1, 1, 5, 3), &[2], false).unwrap(), (1, 4));
    }
}
