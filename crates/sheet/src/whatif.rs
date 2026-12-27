//! 高级筛选 (criteria range, in place or copied, 不重复记录) and 模拟分析:
//! 单变量求解 and 模拟运算表 (one- and two-variable `TABLE()`s, saved as
//! `<f t="dataTable">` and refreshed in place because IronCalc can't
//! evaluate them).

use crate::{Workbook, audit::Source, calc, column_name, printing::Rect};
use calc::cell::CellValue;
use pureoffice_opc::xml::raw_attr;
use calc::types::{Cell, CellType};
use std::collections::{BTreeSet, HashMap, HashSet};

/// A 模拟运算表: `range` holds the results; the input values sit in the
/// row above and / or the column left of it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct DataTable { pub range: Rect, pub row_input: Option<(i32, i32)>, pub col_input: Option<(i32, i32)> }

/// An in-place 高级筛选: its list and the rows it left out.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct AdvFilter { pub list: Rect, pub out: std::collections::BTreeSet<i32> }

/// Records 高级筛选 copied: where to, how wide, and a mark of each row as it
/// was written, to tell that it is still that.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct AdvCopy { pub at: (i32, i32), pub width: i32, pub rows: Vec<u64> }

/// Data tables whose results never settle, as each changes what another reads.
pub const CIRCLE: &str = "The data tables read each other in a circle";
/// How often tables that read each other are filled before giving up.
const ROUNDS: usize = 20;

/// Cells that hold a formula or part of its spilled result: (sheet, column, row).
type Formulas = BTreeSet<(u32, i32, i32)>;

/// What formula cells (sheet, row, column) read: as `written`, and the ranges
/// that turned up as they were `computed` (INDIRECT, OFFSET).
#[derive(Default)]
struct Reads { written: HashMap<(u32, i32, i32), Vec<Source>>, computed: HashMap<(u32, i32, i32), HashSet<Source>> }

/// The 模拟运算表 to fill, by sheet, then as they were made; others name them by index.
#[derive(PartialEq)]
struct Plan {
    tables: Vec<(u32, DataTable)>,
    /// The order: a table comes after those it reads. Several in one group read each other.
    groups: Vec<Vec<usize>>,
    /// For each table, those it reads that the values it tries out change:
    /// they are filled again for every one of them.
    along: Vec<Vec<usize>>,
}

impl DataTable {
    fn inputs(&self) -> impl Iterator<Item = (i32, i32)> { [self.row_input, self.col_input].into_iter().flatten() }
}

impl AdvFilter {
    /// `n` rows (`rows`) or columns put in at `at`, or taken out (`n` < 0).
    pub(crate) fn shift(&mut self, rows: bool, at: i32, n: i32) {
        let (lo, hi) = if rows { (&mut self.list.0, &mut self.list.2) } else { (&mut self.list.1, &mut self.list.3) };
        for x in [lo, hi] { if *x >= at { *x = (*x + n).max(at) } }
        if rows { self.out = self.out.iter().filter(|&&r| r < at || r >= at - n).map(|&r| if r < at { r } else { r + n }).collect(); }
    }
}

fn cell_name((r, c): (i32, i32)) -> String { format!("{}{r}", column_name(c)) }

/// `*` / `?` matching of the whole of `s`, or of how it begins (`~` escapes).
/// Only the last `*` ever takes more, so the work is at most the two lengths
/// multiplied, however many there are.
fn wildcard(p: &str, s: &str, begins: bool) -> bool {
    #[derive(PartialEq)]
    enum T { Any, One, Is(char) }
    let mut tokens = vec![];
    let mut it = p.chars();
    while let Some(c) = it.next() {
        tokens.push(match c { '*' => T::Any, '?' => T::One, '~' => T::Is(it.next().unwrap_or('~')), c => T::Is(c) });
    }
    if begins { tokens.push(T::Any) }
    let s: Vec<char> = s.chars().collect();
    let (mut i, mut j, mut star) = (0, 0, None);
    while j < s.len() {
        match tokens.get(i) {
            Some(T::Any) => { i += 1; star = Some((i, j)); }
            Some(T::One) => { i += 1; j += 1; }
            Some(T::Is(c)) if *c == s[j] => { i += 1; j += 1; }
            _ => match &mut star { Some((after, from)) => { *from += 1; (i, j) = (*after, *from); } None => return false },
        }
    }
    tokens[i..].iter().all(|t| *t == T::Any)
}

/// One condition of a criteria cell against a value.
/// What typing gives back `v` as a value: text keeps its quote, an error
/// (`#DIV/0!`) goes in bare so it stays an error.
fn typed(v: &CellValue, error: bool) -> String {
    match v { CellValue::Number(n) => n.to_string(), CellValue::Boolean(b) => if *b { "TRUE".into() } else { "FALSE".into() }, CellValue::String(s) if error => s.clone(), CellValue::String(s) if !s.is_empty() => format!("'{s}"), _ => String::new() }
}

fn matches(crit: &str, num: Option<f64>, text: &str) -> bool {
    let crit = crit.trim();
    if crit.is_empty() { return true }
    let (op, v) = [">=", "<=", "<>", ">", "<", "="].iter().find_map(|o| crit.strip_prefix(o).map(|v| (*o, v.trim()))).unwrap_or(("", crit));
    let want = v.parse::<f64>().ok();
    let (a, b) = (text.to_lowercase(), v.to_lowercase());
    let cmp = match (num, want) { (Some(n), Some(w)) => n.partial_cmp(&w), _ if num.is_none() && want.is_none() => Some(a.cmp(&b)), _ => None };
    match op {
        "" => match (num, want) { (Some(n), Some(w)) => n == w, _ => if b.contains('*') || b.contains('?') { wildcard(&b, &a, true) } else { a.starts_with(&b) } },
        "=" if v.is_empty() => text.is_empty(),
        "<>" if v.is_empty() => !text.is_empty(),
        "=" => match (num, want) { (Some(n), Some(w)) => n == w, _ => wildcard(&b, &a, false) },
        "<>" => !match (num, want) { (Some(n), Some(w)) => n == w, _ => wildcard(&b, &a, false) },
        ">" => cmp == Some(std::cmp::Ordering::Greater),
        "<" => cmp == Some(std::cmp::Ordering::Less),
        ">=" => matches!(cmp, Some(std::cmp::Ordering::Greater | std::cmp::Ordering::Equal)),
        _ => matches!(cmp, Some(std::cmp::Ordering::Less | std::cmp::Ordering::Equal)),
    }
}

impl Workbook {
    /// `Sheet2!$A$1:$C$3`, `A1:C3` or `B2` (on `sheet`) as a sheet and a range.
    pub fn parse_area(&self, text: &str, sheet: u32) -> Option<(u32, Rect)> {
        let text = text.trim().trim_start_matches('=');
        let (s, r) = match text.rsplit_once('!') { Some((s, r)) => (self.sheet_names().iter().position(|n| n.eq_ignore_ascii_case(&s.trim_matches('\'').replace("''", "'")))? as u32, r), None => (sheet, text) };
        let r = r.replace('$', "");
        let range = crate::autofilter::ref_range(&r).or_else(|| crate::autofilter::cell_ref(&r).map(|(a, b)| (a, b, a, b)))?;
        Some((s, (range.0.min(range.2), range.1.min(range.3), range.0.max(range.2), range.1.max(range.3))))
    }

    pub(crate) fn number_at(&self, sheet: u32, r: i32, c: i32) -> Option<f64> {
        match self.model.get_model().get_cell_value_by_index(sheet, r, c) { Ok(CellValue::Number(n)) => Some(n), _ => None }
    }

    /// The mark of a row's cells in [`AdvCopy`].
    fn row_mark(&self, sheet: u32, r: i32, (c1, c2): (i32, i32)) -> u64 {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        for c in c1..=c2 { self.model.get_cell_content(sheet, r, c).unwrap_or_default().hash(&mut h); }
        h.finish()
    }

    /// 高级筛选: rows of `list` (header row first) that meet any row of
    /// the criteria range (cells of a row all hold); shown in place or copied
    /// under `copy_to`. Returns how many records matched.
    pub fn advanced_filter(&mut self, sheet: u32, list: Rect, crit: (u32, Rect), copy_to: Option<(u32, i32, i32)>, unique: bool) -> Result<usize, String> {
        if copy_to.is_some() { return self.all_or_nothing(|wb| wb.run_advanced_filter(sheet, list, crit, copy_to, unique)) }
        self.run_advanced_filter(sheet, list, crit, copy_to, unique)
    }

    fn run_advanced_filter(&mut self, sheet: u32, list: Rect, crit: (u32, Rect), copy_to: Option<(u32, i32, i32)>, unique: bool) -> Result<usize, String> {
        let (r1, c1, r2, c2) = list;
        if r2 <= r1 { return Err("列表区域需要标题行和数据 / The list range needs a header row and data".into()) }
        let head = |s: u32, r: i32, c: i32| self.model.get_formatted_cell_value(s, r, c).unwrap_or_default().trim().to_lowercase();
        let (cs, (k1, kc1, k2, kc2)) = crit;
        // Criteria columns → list columns.
        let mut map = vec![];
        for kc in kc1..=kc2 {
            let h = head(cs, k1, kc);
            if h.is_empty() { continue }
            let c = (c1..=c2).find(|&c| head(sheet, r1, c) == h).ok_or_else(|| format!("条件区域的标题“{h}”不在列表中 / The criteria header \"{h}\" is not in the list"))?;
            map.push((kc, c));
        }
        let conds: Vec<Vec<(i32, String)>> = (k1 + 1..=k2).map(|kr| map.iter().map(|&(kc, c)| (c, self.model.get_formatted_cell_value(cs, kr, kc).unwrap_or_default())).filter(|x| !x.1.trim().is_empty()).collect()).collect();
        let mut seen = std::collections::HashSet::new();
        let keep: Vec<i32> = (r1 + 1..=r2).filter(|&r| {
            let ok = conds.is_empty() || conds.iter().any(|row| row.iter().all(|(c, k)| matches(k, self.number_at(sheet, r, *c), &self.model.get_formatted_cell_value(sheet, r, *c).unwrap_or_default())));
            ok && (!unique || seen.insert((c1..=c2).map(|c| self.model.get_formatted_cell_value(sheet, r, c).unwrap_or_default()).collect::<Vec<_>>()))
        }).collect();
        match copy_to {
            None => {
                // One in-place filter a sheet: the last one's rows come back first.
                self.clear_advanced_filter(sheet)?;
                // `keep` is in order; the list can be long.
                let kept = |r: i32| keep.binary_search(&r).is_ok();
                let mut r = r1 + 1;
                while r <= r2 {
                    if kept(r) { r += 1; continue }
                    let e = (r..=r2).take_while(|&x| !kept(x)).last().unwrap_or(r);
                    self.set_hidden(sheet, true, r, e, true)?;
                    r = e + 1;
                }
                let name = self.sheet_name(sheet).unwrap_or_default();
                let out = (r1 + 1..=r2).filter(|&r| !kept(r)).collect();
                self.x.sheet_mut(&name).adv_filter = Some(AdvFilter { list, out });
                // The records that match show, but for those a folded group or another filter hides.
                self.refresh_hidden(sheet, true, r1 + 1, r2)?;
            }
            Some((ts, tr, tc)) => {
                let (w, h) = (c2 - c1, keep.len() as i32);
                let meet = |a: Rect, b: Rect| a.0 <= b.2 && a.2 >= b.0 && a.1 <= b.3 && a.3 >= b.1;
                let to = (tr, tc, tr + h, tc + w);
                if ts == sheet && meet(to, list) { return Err("复制到的位置不能与列表区域重叠 / The copy-to range can't overlap the list".into()) }
                // Only what the records take is cleared, and what is left of the last
                // copy to this place: under a shorter result it would read as matches.
                let name = self.sheet_name(ts).unwrap_or_default();
                let mut clear = vec![to];
                if let Some(last) = self.x.sheets.get(&name).and_then(|s| s.adv_copy.as_ref()).filter(|l| l.at == (tr, tc)) {
                    for (r, mark) in (tr..).zip(&last.rows) {
                        let row = (r, tc, r, tc + last.width);
                        if r <= to.2 && last.width <= w || ts == sheet && meet(row, list) || ts == cs && meet(row, crit.1) || self.row_mark(ts, r, (row.1, row.3)) != *mark { continue }
                        match clear.last_mut().filter(|a| a.2 + 1 == r && a.3 == row.3) { Some(a) => a.2 = r, None => clear.push(row) }
                    }
                }
                if clear.iter().any(|a| !self.range_editable(ts, *a)) { return Err(crate::protection::LOCKED.into()) }
                // Every value first: clearing and writing recalculate, and the
                // records' formulas may read the cells being overwritten.
                let rows: Vec<Vec<(String, Option<String>)>> = std::iter::once(r1).chain(keep.iter().copied()).map(|r| (c1..=c2).map(|c| {
                    let content = self.model.get_cell_content(sheet, r, c).unwrap_or_default();
                    let value = self.model.get_model().get_cell_value_by_index(sheet, r, c);
                    // Numbers by value (a date's hidden time kept), formulas by their result.
                    let v = match &value { Ok(CellValue::Number(n)) => n.to_string(), _ if !content.starts_with('=') => content, Ok(CellValue::Boolean(b)) => if *b { "TRUE".into() } else { "FALSE".into() }, Ok(CellValue::String(s)) => s.clone(), _ => String::new() };
                    // An error's value is a string too, but it is copied as the error.
                    let is_text = self.model.get_cell_type(sheet, r, c).is_ok_and(|t| t == calc::types::CellType::Text);
                    (v, match value { Ok(CellValue::String(text)) if is_text => Some(text), _ => None })
                }).collect()).collect();
                for (a, b, c, d) in clear { self.model.range_clear_contents(&calc::expressions::types::Area { sheet: ts, row: a, column: b, width: d - b + 1, height: c - a + 1 })?; }
                for (i, row) in rows.into_iter().enumerate() {
                    for (j, (v, text)) in row.into_iter().enumerate() {
                        if v.is_empty() { continue }
                        let (row, col) = (tr + i as i32, tc + j as i32);
                        self.model.set_user_input(ts, row, col, &v)?;
                        // Text stays text: '001 must not turn into 1, "=1+1" into a formula or "#N/A" into an error.
                        if let Some(text) = text {
                            let same = self.model.get_cell_type(ts, row, col).is_ok_and(|t| t == calc::types::CellType::Text) && matches!(self.model.get_model().get_cell_value_by_index(ts, row, col), Ok(CellValue::String(ref now)) if *now == text);
                            if !same || self.model.get_cell_content(ts, row, col).unwrap_or_default().starts_with('=') { self.model.set_user_input(ts, row, col, &format!("'{text}"))?; }
                        }
                    }
                }
                let rows = (tr..=to.2).map(|r| self.row_mark(ts, r, (tc, to.3))).collect();
                self.x.sheet_mut(&name).adv_copy = Some(AdvCopy { at: (tr, tc), width: w, rows });
            }
        }
        // Manual calculation keeps its cached results until F9.
        self.auto_evaluate();
        Ok(keep.len())
    }

    /// 全部显示 after an in-place 高级筛选.
    pub fn clear_advanced_filter(&mut self, sheet: u32) -> Result<bool, String> {
        let name = self.sheet_name(sheet).unwrap_or_default();
        let Some(AdvFilter { list: (r1, _, r2, _), .. }) = self.x.sheet_mut(&name).adv_filter.take() else { return Ok(false) };
        self.refresh_hidden(sheet, true, r1 + 1, r2)?;
        Ok(true)
    }

    /// 单变量求解: the value of `changing` that makes the formula in `set`
    /// equal `target` (secant steps, then bisection over a sign change).
    /// The value stays in the cell; the old content comes back on failure.
    pub fn goal_seek(&mut self, sheet: u32, set: (i32, i32), target: f64, changing: (i32, i32)) -> Result<f64, String> {
        if !self.model.get_cell_content(sheet, set.0, set.1)?.starts_with('=') { return Err("目标单元格必须包含公式 / The set cell must contain a formula".into()) }
        // As stored (a date's hidden time too), to start from and to put back.
        let old = self.raw_input(sheet, changing.0, changing.1);
        if old.starts_with('=') { return Err("可变单元格必须包含数值 / The changing cell must contain a value".into()) }
        self.takes_input(sheet, [changing], true)?;
        let f = |wb: &mut Workbook, x: f64| -> Option<f64> {
            wb.model.set_user_input(sheet, changing.0, changing.1, &x.to_string()).ok()?;
            wb.model.evaluate();
            wb.number_at(sheet, set.0, set.1).map(|y| y - target).filter(|y| y.is_finite())
        };
        let tol = 1e-9 * (1. + target.abs());
        let mut x0 = self.number_at(sheet, changing.0, changing.1).unwrap_or(0.);
        let mut y0 = f(self, x0);
        let mut x1 = if x0 == 0. { 1. } else { x0 * 1.01 };
        let mut found = None;
        if y0.is_some_and(|y| y.abs() <= tol) { found = Some(x0) }
        for _ in 0..100 {
            if found.is_some() { break }
            let Some(y1) = f(self, x1) else { break };
            if y1.abs() <= tol { found = Some(x1); break }
            let Some(ya) = y0 else { (x0, y0) = (x1, Some(y1)); x1 += 1.; continue };
            if ya.signum() != y1.signum() {
                // A sign change: bisect.
                let (mut a, mut b, mut fa) = (x0, x1, ya);
                for _ in 0..200 {
                    let m = (a + b) / 2.;
                    let Some(fm) = f(self, m) else { break };
                    if fm.abs() <= tol { found = Some(m); break }
                    if (b - a).abs() < 1e-12 * (1. + m.abs()) {
                        // The interval closed: a jump (no solution) unless the value got there.
                        if fm.abs() <= 1e-6 * (1. + target.abs()) { found = Some(m) }
                        break
                    }
                    if fm.signum() == fa.signum() { (a, fa) = (m, fm) } else { b = m }
                }
                break
            }
            let next = if y1 != ya { x1 - y1 * (x1 - x0) / (y1 - ya) } else { x1 * 2. + 1. };
            if !next.is_finite() { break }
            (x0, y0, x1) = (x1, Some(y1), next);
        }
        match found {
            Some(x) => { f(self, x); Ok(x) }
            None => { self.model.set_user_input(sheet, changing.0, changing.1, &old)?; self.model.evaluate(); Err("单变量求解未找到解 / Goal Seek may not have found a solution".into()) }
        }
    }

    /// 模拟运算表 on `sel` (input values in its first row / column, the
    /// formula(s) beside them); fills the results.
    pub fn create_data_table(&mut self, sheet: u32, sel: Rect, row_input: Option<(i32, i32)>, col_input: Option<(i32, i32)>) -> Result<(), String> {
        let (r1, c1, r2, c2) = sel;
        if row_input.is_none() && col_input.is_none() { return Err("请输入引用行或列的单元格 / Enter a row or column input cell".into()) }
        if r2 <= r1 || c2 <= c1 { return Err("请选择包含输入值和公式的区域 / Select the input values and formulas".into()) }
        let dt = DataTable { range: (r1 + 1, c1 + 1, r2, c2), row_input, col_input };
        for i in [row_input, col_input].into_iter().flatten() { if (dt.range.0..=dt.range.2).contains(&i.0) && (dt.range.1..=dt.range.3).contains(&i.1) { return Err("输入单元格不能在结果区域内 / The input cell can't be in the results".into()) } }
        let name = self.sheet_name(sheet).ok_or("no sheet")?;
        let s = self.x.sheet_mut(&name);
        if s.data_tables.iter().any(|d| d.range.0.max(dt.range.0) <= d.range.2.min(dt.range.2) && d.range.1.max(dt.range.1) <= d.range.3.min(dt.range.3)) { return Err("与已有的模拟运算表重叠 / Overlaps another data table".into()) }
        if !self.range_editable(sheet, dt.range) { return Err(crate::protection::LOCKED.into()) }
        self.x.sheet_mut(&name).data_tables.push(dt.clone());
        // Only a table that could be filled is one.
        self.fill_data_tables(None, Some(&(sheet, dt))).inspect_err(|_| { self.x.sheet_mut(&name).data_tables.pop(); })
    }

    /// The data table whose results include a cell.
    pub fn data_table_at(&self, sheet: u32, r: i32, c: i32) -> Option<DataTable> {
        let n = self.sheet_name(sheet)?;
        self.x.sheets.get(&n)?.data_tables.iter().find(|d| (d.range.0..=d.range.2).contains(&r) && (d.range.1..=d.range.3).contains(&c)).cloned()
    }

    /// Fill the tables (`just` one, or all of them), each after those whose
    /// results it reads. `only` (计算工作表) fills those of one sheet and leaves
    /// the other sheets' results as they were, all the way through. One that
    /// can't be filled keeps its results and doesn't hold up the others.
    pub(crate) fn fill_data_tables(&mut self, only: Option<u32>, just: Option<&(u32, DataTable)>) -> Result<(), String> {
        let mut tables = vec![];
        for (i, name) in (0..).zip(self.sheet_names()) {
            if only.is_none_or(|s| s == i) && let Some(s) = self.x.sheets.get(&name) { tables.extend(s.data_tables.iter().map(|d| (i, d.clone()))); }
        }
        let which: Vec<usize> = (0..tables.len()).filter(|&i| just.is_none_or(|j| *j == tables[i])).collect();
        self.model.pause_evaluation();
        let (several, mut reads) = (tables.len() > 1, Reads::default());
        if several {
            self.model.watch_computed_ranges(true);
            self.evaluate_for(only);
            self.note_computed(&mut reads);
        }
        let mut plan = self.plan_tables(tables, &mut reads);
        let done = loop {
            let done = self.settle(&plan, &which, only);
            // Filling them may have shown cells read that no formula names.
            if !several || !self.note_computed(&mut reads) { break done }
            let next = self.plan_tables(plan.tables.clone(), &mut reads);
            if next == plan { break done }
            plan = next;
        };
        self.model.watch_computed_ranges(false);
        if self.calc_mode() != crate::calcmode::CalcMode::Manual { self.model.resume_evaluation(); }
        done
    }

    fn evaluate_for(&mut self, only: Option<u32>) { if let Some(sheet) = only { self.model.evaluate_sheet(sheet) } else { self.model.evaluate() } }

    /// Takes down what formulas read since the last time; whether any of it is new.
    fn note_computed(&mut self, reads: &mut Reads) -> bool {
        let mut new = false;
        for (cell, a, b) in self.model.watch_computed_ranges(true) {
            let source = Source { sheet: a.sheet, range: (a.row.min(b.row), a.column.min(b.column), a.row.max(b.row), a.column.max(b.column)) };
            new |= reads.computed.entry((cell.sheet, cell.row, cell.column)).or_default().insert(source);
        }
        new
    }

    /// Which tables read which, themselves or through other formulas.
    fn plan_tables(&self, tables: Vec<(u32, DataTable)>, known: &mut Reads) -> Plan {
        let n = tables.len();
        if n < 2 { return Plan { tables, groups: vec![vec![0]; n], along: vec![vec![]; n] } }
        let m = self.model.get_model();
        let formulas: Formulas = m.get_all_cells().into_iter()
            .filter(|x| m.workbook.worksheets[x.index as usize].cell(x.row, x.column).is_some_and(|c| c.has_formula() || matches!(*c, Cell::SpillCell { .. })))
            .map(|x| (x.index, x.column, x.row)).collect();
        // Whether a table reads another's results, and another's input cells.
        let (mut reads, mut tried) = (vec![vec![false; n]; n], vec![vec![false; n]; n]);
        for (i, (sheet, dt)) in tables.iter().enumerate() {
            let (r1, c1, r2, c2) = dt.range;
            let source = |a, b, c, d| Source { sheet: *sheet, range: (a, b, c, d) };
            let (above, left) = (source(r1 - 1, c1, r1 - 1, c2), source(r1, c1 - 1, r2, c1 - 1));
            let (values, formula) = match (dt.row_input, dt.col_input) {
                (Some(_), Some(_)) => (vec![above, left], source(r1 - 1, c1 - 1, r1 - 1, c1 - 1)),
                (Some(_), None) => (vec![above], left),
                _ => (vec![left], above),
            };
            let own: Vec<_> = dt.inputs().map(|(r, c)| (*sheet, c, r)).collect();
            self.follow(values, formulas.clone(), &[], &tables, known, (&mut reads[i], &mut tried[i]));
            // The formula reads the values tried out, not what the input cells hold.
            self.follow(vec![formula], formulas.clone(), &own, &tables, known, (&mut reads[i], &mut tried[i]));
        }
        // And what those read in turn.
        for k in 0..n { for i in 0..n { if reads[i][k] { for j in 0..n { reads[i][j] |= reads[k][j]; } } } }
        let along = (0..n).map(|i| (0..n).filter(|&j| reads[i][j] && !reads[j][i] && (tried[j][i] || (0..n).any(|k| reads[j][k] && tried[k][i]))).collect()).collect();
        let (mut todo, mut groups) = ((0..n).collect::<Vec<_>>(), vec![]);
        while let Some(&first) = todo.iter().find(|&&i| todo.iter().all(|&j| !reads[i][j] || reads[j][i])) {
            let (group, rest) = todo.iter().partition(|&&j| j == first || reads[first][j]);
            (todo, _) = (rest, groups.push(group));
        }
        Plan { tables, groups, along }
    }

    /// Marks the tables whose results the cells `from` read, through any of
    /// `formulas`, and those whose input cells they read; cells in `not` have
    /// other values then.
    fn follow(&self, from: Vec<Source>, mut formulas: Formulas, not: &[(u32, i32, i32)], tables: &[(u32, DataTable)], known: &mut Reads, (reads, tried): (&mut [bool], &mut [bool])) {
        for cell in not { formulas.remove(cell); }
        let sheets = &self.model.get_model().workbook.worksheets;
        let (mut todo, mut seen) = (from, HashSet::new());
        while let Some(source) = todo.pop() {
            if !seen.insert(source) { continue }
            let Source { sheet, range: (r1, c1, r2, c2) } = source;
            for (i, (s, dt)) in tables.iter().enumerate().filter(|(_, t)| t.0 == sheet) {
                let d = dt.range;
                reads[i] |= d.0.max(r1) <= d.2.min(r2) && d.1.max(c1) <= d.3.min(c2);
                tried[i] |= dt.inputs().any(|(r, c)| (r1..=r2).contains(&r) && (c1..=c2).contains(&c) && !not.contains(&(*s, c, r)));
            }
            let mut at = (sheet, c1, r1);
            while let Some(&(s, c, r)) = formulas.range(at..).next() && s == sheet && c <= c2 {
                if r < r1 { at = (s, c, r1); continue }
                if r > r2 { at = (s, c + 1, r1); continue }
                formulas.remove(&(s, c, r));
                if let Some(more) = known.computed.get(&(s, r, c)) { todo.extend(more.iter().copied()); }
                if let Some(&Cell::SpillCell { a: (r, c), .. }) = sheets[s as usize].cell(r, c).as_deref() { todo.push(Source { sheet, range: (r, c, r, c) }); continue }
                todo.extend(known.written.entry((s, r, c)).or_insert_with(|| self.precedents(s, r, c)).iter().copied());
            }
        }
    }

    /// Fill those of `which`, in the plan's order; tables that read each other
    /// until none of their results changes any more.
    fn settle(&mut self, plan: &Plan, which: &[usize], only: Option<u32>) -> Result<(), String> {
        let mut done = Ok(());
        for group in &plan.groups {
            let group: Vec<usize> = group.iter().copied().filter(|i| which.contains(i)).collect();
            if let [i] = group[..] { done = done.and(self.fill_data_table(plan, i, only).map(|_| ())); }
            if group.len() < 2 { continue }
            let (before, mut end) = (self.table_results(plan, &group), Err(CIRCLE.to_string()));
            for _ in 0..ROUNDS {
                let (mut changed, mut filled) = (false, Ok(()));
                for &i in &group { match self.fill_data_table(plan, i, only) { Ok(c) => changed |= c, Err(e) => filled = filled.and(Err(e)) } }
                if !changed { end = filled; break }
            }
            if end.as_ref().is_err_and(|e| e == CIRCLE) { self.put_results(before); self.evaluate_for(only); }
            done = done.and(end);
        }
        done
    }

    /// What the result cells of some tables hold, for [`Self::put_results`].
    fn table_results(&self, plan: &Plan, which: &[usize]) -> Vec<(u32, i32, i32, String)> {
        which.iter().map(|&i| &plan.tables[i]).flat_map(|(s, dt)| {
            let (r1, c1, r2, c2) = dt.range;
            (r1..=r2).flat_map(move |r| (c1..=c2).map(move |c| (*s, r, c)))
        }).map(|(s, r, c)| (s, r, c, self.raw_input(s, r, c))).collect()
    }

    fn put_results(&mut self, list: Vec<(u32, i32, i32, String)>) {
        // They were there, so the cells take them.
        for (s, r, c, v) in list { if self.raw_input(s, r, c) != v { let _ = self.model.set_user_input(s, r, c, &v); } }
    }

    /// Fill one table's results; whether any changed. The input cells have
    /// their own content again afterwards, also when it fails.
    fn fill_data_table(&mut self, plan: &Plan, i: usize, only: Option<u32>) -> Result<bool, String> {
        let ((sheet, dt), along) = (&plan.tables[i], &plan.along[i]);
        let (sheet, (r1, c1, r2, c2)) = (*sheet, dt.range);
        let inputs: Vec<(i32, i32)> = dt.inputs().collect();
        self.takes_input(sheet, inputs.iter().copied(), true)?;
        self.takes_input(sheet, (r1..=r2).flat_map(|r| (c1..=c2).map(move |c| (r, c))), false)?;
        let saved: Vec<String> = inputs.iter().map(|&(r, c)| self.raw_input(sheet, r, c)).collect();
        let others = self.table_results(plan, along);
        // The input values as they are now: a formula among them goes in as its
        // value (=A1+1 written into A1 would be circular).
        let value = |wb: &Self, (r, c): (i32, i32)| {
            let m = wb.model.get_model();
            typed(&m.get_cell_value_by_index(sheet, r, c).unwrap_or(CellValue::None), m.get_cell_type(sheet, r, c).is_ok_and(|t| t == CellType::ErrorValue))
        };
        // Which input gets which value, and which results then come from which formula.
        type Trial = (Vec<((i32, i32), String)>, Vec<((i32, i32), (i32, i32))>);
        let trials: Vec<Trial> = match (dt.row_input, dt.col_input) {
            (Some(ri), Some(ci)) => (r1..=r2).flat_map(|r| (c1..=c2).map(move |c| (r, c))).map(|(r, c)| (vec![(ri, value(self, (r1 - 1, c))), (ci, value(self, (r, c1 - 1)))], vec![((r, c), (r1 - 1, c1 - 1))])).collect(),
            (Some(ri), None) => (c1..=c2).map(|c| (vec![(ri, value(self, (r1 - 1, c)))], (r1..=r2).map(|r| ((r, c), (r, c1 - 1))).collect())).collect(),
            (None, Some(ci)) => (r1..=r2).map(|r| (vec![(ci, value(self, (r, c1 - 1)))], (c1..=c2).map(|c| ((r, c), (r1 - 1, c))).collect())).collect(),
            _ => vec![],
        };
        let (mut out, mut tried) = (vec![], Ok(()));
        for (sets, from) in trials {
            for ((r, c), v) in sets { tried = tried.and_then(|_| self.model.set_user_input(sheet, r, c, &v)); }
            if tried.is_err() { break }
            self.evaluate_for(only);
            // One of them that can't be filled is reported in its own turn.
            if !along.is_empty() { let _ = self.settle(plan, along, only); }
            out.extend(from.into_iter().map(|(to, from)| (to, value(self, from))));
        }
        for (&(r, c), v) in inputs.iter().zip(&saved) { tried = tried.and(self.model.set_user_input(sheet, r, c, v)); }
        self.put_results(others);
        let mut changed = false;
        if tried.is_ok() {
            for ((r, c), text) in out {
                changed |= value(self, (r, c)) != text;
                // Results are values: text stays text ("001", "=1+1"), an error an error.
                if self.raw_input(sheet, r, c) != text { tried = tried.and(self.model.set_user_input(sheet, r, c, &text)); }
            }
        }
        self.evaluate_for(only);
        tried.map(|_| changed)
    }

    pub fn has_data_tables(&self) -> bool { self.x.sheets.values().any(|s| !s.data_tables.is_empty()) }

    /// Recompute every 模拟运算表 (after edits in 自动 mode, or on F9).
    pub fn refresh_data_tables(&mut self) -> Result<(), String> { self.fill_data_tables(None, None) }

    /// Clearing a data table's results removes it.
    pub fn drop_data_tables_in(&mut self, sheet: u32, area: Rect) {
        let Some(n) = self.sheet_name(sheet) else { return };
        if let Some(s) = self.x.sheets.get_mut(&n) { s.data_tables.retain(|d| !(area.0 <= d.range.0 && area.1 <= d.range.1 && area.2 >= d.range.2 && area.3 >= d.range.3)); }
    }
}

/// Rows / columns inserted (n > 0) or deleted at `at`: tables move with
/// their cells; one that loses cells or an input goes (its values stay).
pub(crate) fn shift(list: &mut Vec<DataTable>, rows: bool, at: i32, n: i32) {
    let gone = |x: i32| n < 0 && x >= at && x < at - n;
    let mv = |x: i32| if x >= at { x + n } else { x };
    list.retain(|d| {
        let (a, b) = if rows { (d.range.0 - 1, d.range.2) } else { (d.range.1 - 1, d.range.3) };
        let pick = |p: (i32, i32)| if rows { p.0 } else { p.1 };
        !((a..=b).any(gone) || [d.row_input, d.col_input].into_iter().flatten().any(|p| gone(pick(p))) || (n > 0 && at > a && at <= b))
    });
    for d in list.iter_mut() {
        if rows { d.range.0 = mv(d.range.0); d.range.2 = mv(d.range.2); } else { d.range.1 = mv(d.range.1); d.range.3 = mv(d.range.3); }
        for p in [&mut d.row_input, &mut d.col_input].into_iter().flatten() { if rows { p.0 = mv(p.0) } else { p.1 = mv(p.1) } }
    }
}

/// The next `<f t="dataTable" …>`: where it starts, and its start tag up to the `>`.
fn next_table(xml: &str) -> Option<(usize, &str)> {
    let mut from = 0;
    while let Some(i) = xml[from..].find("dataTable").map(|i| from + i) {
        from = i + 1;
        let Some(f) = xml[..i].rfind("<f ") else { continue };
        let tag = &xml[f..xml[f..].find('>').map_or(xml.len(), |e| f + e)];
        if f + tag.len() > i && raw_attr(tag, "t") == Some("dataTable") { return Some((f, tag)) }
    }
    None
}

/// `<f t="dataTable">`s of a sheet: (anchor cell, table).
pub(crate) fn read_sheet(xml: &str) -> Vec<DataTable> {
    let mut out = vec![];
    let mut rest = xml;
    while let Some((f, tag)) = next_table(rest) {
        rest = &rest[f + tag.len()..];
        let attr = |k: &str| raw_attr(tag, k).map(str::to_string);
        let Some(range) = attr("ref").and_then(|r| crate::autofilter::ref_range(&r).or_else(|| crate::autofilter::cell_ref(&r).map(|(a, b)| (a, b, a, b)))) else { continue };
        let (r1, r2) = (attr("r1").and_then(|r| crate::autofilter::cell_ref(&r)), attr("r2").and_then(|r| crate::autofilter::cell_ref(&r)));
        let flag = |k: &str| attr(k).is_some_and(|v| v == "1" || v == "true");
        let dt = if flag("dt2D") { DataTable { range, row_input: r1, col_input: r2 } } else if flag("dtr") { DataTable { range, row_input: r1, col_input: None } } else { DataTable { range, row_input: None, col_input: r1 } };
        out.push(dt);
    }
    out
}

/// IronCalc refuses `<f t="dataTable">`: drop them (the cached values stay).
pub(crate) fn strip(xml: &str) -> Option<String> {
    next_table(xml)?;
    let mut out = String::with_capacity(xml.len());
    let mut rest = xml;
    while let Some((f, _)) = next_table(rest) {
        out.push_str(&rest[..f]);
        let after = &rest[f..];
        let close = after.find('>').unwrap_or(after.len() - 1);
        rest = if after[..close].ends_with('/') { &after[close + 1..] } else { after.find("</f>").map_or(&after[close + 1..], |e| &after[e + 4..]) };
    }
    out.push_str(rest);
    Some(out)
}

/// Writing them back: on the anchor (top-left result) cell.
pub(crate) fn apply(pkg: &mut pureoffice_opc::Package, wb: &Workbook, rows: &mut crate::cells::Rows) {
    let Some(main) = pkg.main_part() else { return };
    for (name, part) in crate::preserve::sheet_parts(pkg, &main) {
        let Some(tables) = wb.x.sheets.get(&name).map(|s| s.data_tables.clone()).filter(|t| !t.is_empty()) else { continue };
        rows.put(pkg, &part);
        let Some(mut xml) = pkg.text(&part) else { continue };
        for dt in tables {
            let (r1, c1, r2, c2) = dt.range;
            let mut f = format!("<f t=\"dataTable\" ref=\"{}:{}\"", cell_name((r1, c1)), cell_name((r2, c2)));
            match (dt.row_input, dt.col_input) {
                (Some(a), Some(b)) => f += &format!(" dt2D=\"1\" dtr=\"1\" r1=\"{}\" r2=\"{}\"", cell_name(a), cell_name(b)),
                (Some(a), None) => f += &format!(" dt2D=\"0\" dtr=\"1\" r1=\"{}\"", cell_name(a)),
                (None, Some(b)) => f += &format!(" dt2D=\"0\" dtr=\"0\" r1=\"{}\"", cell_name(b)),
                _ => continue,
            }
            f += "/>";
            let key = format!("<c r=\"{}\"", cell_name((r1, c1)));
            let Some(i) = xml.find(&key) else { continue };
            let end = i + xml[i..].find('>').unwrap_or(0);
            if xml[..end].ends_with('/') { xml.replace_range(end - 1..end + 1, &format!(">{f}</c>")); }
            else { xml.insert_str(end + 1, &f); }
        }
        pkg.put(&part, xml, None);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pureoffice_opc::{FileKind, Package};

    fn rows(wb: &mut Workbook, rows: &[&[&str]]) {
        for (r, row) in rows.iter().enumerate() { for (c, v) in row.iter().enumerate() { if !v.is_empty() { wb.model.set_user_input(0, r as i32 + 1, c as i32 + 1, v).unwrap(); } } }
        wb.model.evaluate();
    }

    #[test]
    fn criteria_operators_and_wildcards() {
        assert!(matches(">10", Some(11.), "11") && !matches(">10", Some(10.), "10") && matches(">=10", Some(10.), "10"));
        assert!(matches("东", None, "东部") && !matches("=东", None, "东部") && matches("=东*", None, "东部") && matches("<>西", None, "东"));
        assert!(matches("=", None, "") && !matches("<>", None, "") && matches("5", Some(5.), "5") && matches("a?c", None, "abcd"));
        assert!(!matches(">b", Some(3.), "3") && matches("<m", None, "apple"));
    }

    /// Against the plain definition, over every short pattern and text; and a
    /// pattern with many `*` that fails late takes no longer than any other.
    #[test]
    fn wildcards_match_by_definition_and_in_bounded_time() {
        fn plain(p: &[char], s: &[char]) -> bool {
            match p {
                [] => s.is_empty(),
                ['*', p @ ..] => (0..=s.len()).any(|i| plain(p, &s[i..])),
                ['?', p @ ..] => !s.is_empty() && plain(p, &s[1..]),
                ['~', c, p @ ..] | [c, p @ ..] => s.first() == Some(c) && plain(p, &s[1..]),
            }
        }
        let all = |of: &[char], max: usize| { let mut v = vec![vec![]]; let mut from = 0; for _ in 0..max { let to = v.len(); for i in from..to { for &c in of { let mut w = v[i].clone(); w.push(c); v.push(w); } } from = to; } v };
        let texts = all(&['a', 'b', '*', '~'], 4);
        for p in all(&['a', 'b', '*', '?', '~'], 5) {
            let mut begins = p.clone();
            // A `~` with nothing after it is itself.
            let lone = p.iter().rev().take_while(|c| **c == '~').count() % 2 == 1;
            if lone { begins.push('~'); }
            begins.push('*');
            let (ps, whole) = (p.iter().collect::<String>(), if lone { &begins[..begins.len() - 1] } else { &p[..] });
            for s in &texts {
                let t: String = s.iter().collect();
                assert_eq!((wildcard(&ps, &t, false), wildcard(&ps, &t, true)), (plain(whole, s), plain(&begins, s)), "{ps} {t}");
            }
        }
        let start = std::time::Instant::now();
        let (p, s) = (format!("{}b", "*a".repeat(100)), "a".repeat(32_000));
        for _ in 0..100 { assert!(!wildcard(&p, &s, false) && wildcard(&p, &format!("{s}b"), false)); }
        assert!(matches("*a*a?", None, "xaya1z") && !matches("=*a*a?", None, "xaya1z") && matches("甲*~", None, "甲乙~丙"));
        assert!(start.elapsed().as_secs() < 10, "{:?}", start.elapsed());
    }

    #[test]
    fn advanced_filter_in_place_copy_and_unique() {
        let mut wb = Workbook::new("adv");
        rows(&mut wb, &[&["地区", "金额"], &["东", "10"], &["西", "20"], &["东", "30"], &["北", "5"], &["东", "10"], &[], &["地区", "金额"], &["东", ">15"], &["北", ""]]);
        // (东 and >15) or 北.
        assert_eq!(wb.advanced_filter(0, (1, 1, 6, 2), (0, (8, 1, 10, 2)), None, false).unwrap(), 2);
        let hidden: Vec<i32> = (2..=6).filter(|&r| wb.model.get_model().is_row_hidden(0, r).unwrap()).collect();
        assert_eq!(hidden, [2, 3, 6]);
        assert!(wb.clear_advanced_filter(0).unwrap());
        assert!((2..=6).all(|r| !wb.model.get_model().is_row_hidden(0, r).unwrap()));
        // Copy 不重复记录 of 东 elsewhere.
        wb.model.set_user_input(0, 10, 1, "").unwrap();
        wb.model.set_user_input(0, 9, 2, "").unwrap();
        assert_eq!(wb.advanced_filter(0, (1, 1, 6, 2), (0, (8, 1, 9, 2)), Some((0, 1, 5)), true).unwrap(), 2);
        let got: Vec<String> = (1..=4).map(|r| format!("{}{}", wb.model.get_formatted_cell_value(0, r, 5).unwrap(), wb.model.get_formatted_cell_value(0, r, 6).unwrap())).collect();
        assert_eq!(got, ["地区金额", "东10", "东30", ""]);
        assert!(wb.advanced_filter(0, (1, 1, 6, 2), (0, (8, 1, 9, 2)), Some((0, 3, 2)), false).is_err());
        wb.model.set_user_input(0, 8, 1, "城市").unwrap();
        assert!(wb.advanced_filter(0, (1, 1, 6, 2), (0, (8, 1, 9, 2)), None, false).is_err());
    }

    #[test]
    fn filters_leave_folded_groups_folded() {
        use crate::outline::Group;
        let hidden = |wb: &Workbook| (1..=7).filter(|&r| wb.model.get_model().is_row_hidden(0, r).unwrap()).collect::<Vec<_>>();
        let book = || {
            let mut wb = Workbook::new("folded");
            rows(&mut wb, &[&["地区", "金额", "", "金额"], &["东", "10", "", ">5"], &["西", "20"], &["东", "3"], &["北", "4"], &["东", "50"]]);
            wb.group(0, true, 2, 4).unwrap();
            wb.set_group_collapsed(0, true, Group { level: 1, start: 2, end: 4 }, true).unwrap();
            assert_eq!(hidden(&wb), [2, 3, 4]);
            wb
        };
        let unfold = |wb: &mut Workbook, open: bool| wb.set_group_collapsed(0, true, Group { level: 1, start: 2, end: 4 }, !open).unwrap();
        // 高级筛选 in place: 2, 3 and 6 match, 4 and 5 don't.
        let mut wb = book();
        assert_eq!(wb.advanced_filter(0, (1, 1, 6, 2), (0, (1, 4, 2, 4)), None, false).unwrap(), 3);
        assert_eq!(hidden(&wb), [2, 3, 4, 5]);
        unfold(&mut wb, true);
        assert_eq!(hidden(&wb), [4, 5]);
        unfold(&mut wb, false);
        assert!(wb.clear_advanced_filter(0).unwrap());
        assert_eq!(hidden(&wb), [2, 3, 4]);
        // The filter buttons: set, changed, cleared, turned off.
        let only = |v: &str| Some([v.to_string()].into_iter().collect());
        let mut wb = book();
        wb.select((1, 1), (1, 1));
        wb.toggle_filter().unwrap();
        wb.filter_values(1, only("东")).unwrap();
        assert_eq!(hidden(&wb), [2, 3, 4, 5]);
        unfold(&mut wb, true);
        assert_eq!(hidden(&wb), [3, 5]);
        unfold(&mut wb, false);
        wb.filter_values(1, None).unwrap();
        assert_eq!(hidden(&wb), [2, 3, 4]);
        wb.filter_values(1, only("东")).unwrap();
        wb.clear_filter().unwrap();
        assert_eq!(hidden(&wb), [2, 3, 4]);
        wb.filter_values(1, only("东")).unwrap();
        assert!(!wb.toggle_filter().unwrap());
        assert_eq!(hidden(&wb), [2, 3, 4]);
        // A table's: resized, its buttons turned off, turned back into a range.
        for step in 0..3 {
            let mut wb = book();
            let i = wb.create_table(0, (1, 1, 6, 2), true, "TableStyleMedium2", "表", "列").unwrap();
            wb.filter_table = Some(wb.x.tables[i].name.clone());
            wb.filter_values(1, only("北")).unwrap();
            wb.filter_table = None;
            assert_eq!(hidden(&wb), [2, 3, 4, 6]);
            match step {
                0 => { wb.resize_table(i, (1, 1, 3, 2)).unwrap(); wb.resize_table(i, (1, 1, 5, 2)).unwrap(); }
                1 => wb.set_table_flag(i, crate::tables::TableFlag::Filter, false, "").unwrap(),
                _ => wb.convert_table_to_range(i).unwrap(),
            }
            assert_eq!(hidden(&wb), [2, 3, 4], "step {step}");
        }
    }

    #[test]
    fn a_new_advanced_filter_releases_the_last_ones_rows() {
        let mut wb = Workbook::new("adv");
        rows(&mut wb, &[&["地区", "", "地区"], &["东", "", "东"], &["西"], &["东"], &["东"], &["西"]]);
        let hidden = |wb: &Workbook| (2..=6).filter(|&r| wb.model.get_model().is_row_hidden(0, r).unwrap()).collect::<Vec<_>>();
        wb.advanced_filter(0, (1, 1, 6, 1), (0, (1, 3, 2, 3)), None, false).unwrap();
        assert_eq!(hidden(&wb), [3, 6]);
        // A refused one changes nothing.
        assert!(wb.advanced_filter(0, (3, 1, 6, 1), (0, (1, 3, 2, 3)), None, false).is_err());
        assert_eq!(hidden(&wb), [3, 6]);
        wb.advanced_filter(0, (1, 1, 3, 1), (0, (1, 3, 2, 3)), None, false).unwrap();
        assert_eq!(hidden(&wb), [3], "row 6 is outside the new list");
        assert!(wb.clear_advanced_filter(0).unwrap() && hidden(&wb).is_empty());
    }

    #[test]
    fn advanced_filter_copies_text_as_text() {
        let mut wb = Workbook::new("adv");
        rows(&mut wb, &[&["编号", "公式", "数"], &["'001", "=\"=1+\"&\"1\"", "7"]]);
        wb.model.evaluate();
        assert_eq!(wb.advanced_filter(0, (1, 1, 2, 3), (0, (5, 1, 5, 1)), Some((0, 1, 6)), false).unwrap(), 1);
        let value = |c| wb.model.get_model().get_cell_value_by_index(0, 2, c).unwrap();
        assert_eq!(value(6), CellValue::String("001".into()));
        assert_eq!(value(7), CellValue::String("=1+1".into()));
        assert!(!wb.model.get_cell_content(0, 2, 7).unwrap().starts_with("=1"));
        assert_eq!(value(8), CellValue::Number(7.));
        // A date whose format hides its time is copied by value.
        wb.model.set_user_input(0, 2, 3, "45292.5").unwrap();
        wb.model.update_range_style(&calc::expressions::types::Area { sheet: 0, row: 2, column: 3, width: 1, height: 1 }, "num_fmt", "yyyy-mm-dd").unwrap();
        wb.model.evaluate();
        assert_eq!(wb.advanced_filter(0, (1, 1, 2, 3), (0, (5, 1, 5, 1)), Some((0, 1, 6)), false).unwrap(), 1);
        assert_eq!(wb.model.get_model().get_cell_value_by_index(0, 2, 8).unwrap(), CellValue::Number(45292.5));
    }

    #[test]
    fn advanced_filter_tells_error_text_from_errors() {
        use calc::types::CellType::{ErrorValue, Text};
        let mut wb = Workbook::new("adv");
        rows(&mut wb, &[&["甲", "乙", "丙"], &["=\"#DIV/0!\"", "=1/0", "'#N/A"]]);
        wb.model.evaluate();
        assert_eq!(wb.advanced_filter(0, (1, 1, 2, 3), (0, (5, 1, 5, 1)), Some((0, 1, 6)), false).unwrap(), 1);
        assert_eq!([6, 7, 8].map(|c| wb.model.get_cell_type(0, 2, c).unwrap()), [Text, ErrorValue, Text]);
        assert_eq!([6, 7, 8].map(|c| wb.model.get_formatted_cell_value(0, 2, c).unwrap()), ["#DIV/0!", "#DIV/0!", "#N/A"]);
    }

    #[test]
    fn advanced_filter_leaves_manual_calculation_alone() {
        let mut wb = Workbook::new("adv");
        rows(&mut wb, &[&["地区", "", "1", "=C1*10"], &["东"], &["西"], &[], &["地区"], &["东"]]);
        wb.model.evaluate();
        wb.set_calc_mode(crate::calcmode::CalcMode::Manual);
        wb.model.set_user_input(0, 1, 3, "5").unwrap();
        let shown = |wb: &Workbook| wb.model.get_formatted_cell_value(0, 1, 4).unwrap();
        assert_eq!(wb.advanced_filter(0, (1, 1, 3, 1), (0, (5, 1, 6, 1)), None, false).unwrap(), 1);
        assert_eq!(wb.advanced_filter(0, (1, 1, 3, 1), (0, (5, 1, 6, 1)), Some((0, 1, 8)), false).unwrap(), 1);
        assert_eq!((shown(&wb), wb.model.get_formatted_cell_value(0, 2, 8).unwrap()), ("10".into(), "东".into()));
        // Nor does 全部替换, which only writes constants.
        assert_eq!((wb.replace_all("西", "南"), shown(&wb)), (1, "10".into()));
        wb.recalc().unwrap();
        assert_eq!(shown(&wb), "50");
    }

    #[test]
    fn advanced_filter_copies_values_taken_before_the_destination_is_cleared() {
        let mut wb = Workbook::new("adv");
        // A2 reads D2, which the copy overwrites.
        rows(&mut wb, &[&["Value", "", "", "", "", "Value"], &["=D2+1", "", "", "10", "", ">5"]]);
        wb.model.evaluate();
        assert_eq!(wb.advanced_filter(0, (1, 1, 2, 1), (0, (1, 6, 2, 6)), Some((0, 1, 4)), false).unwrap(), 1);
        assert_eq!(wb.model.get_model().get_cell_value_by_index(0, 2, 4).unwrap(), CellValue::Number(11.), "the 11 that matched, not 1");
    }

    #[test]
    fn goal_seek_finds_the_input() {
        let mut wb = Workbook::new("seek");
        rows(&mut wb, &[&["100", "=A1*1.08+5"], &["3", "=A2^2"]]);
        let x = wb.goal_seek(0, (1, 2), 221., (1, 1)).unwrap();
        assert!((x - 200.).abs() < 1e-6, "{x}");
        assert!((wb.number_at(0, 1, 2).unwrap() - 221.).abs() < 1e-6);
        let y = wb.goal_seek(0, (2, 2), 2., (2, 1)).unwrap();
        assert!((y.abs() - 2f64.sqrt()).abs() < 1e-6, "{y}");
        assert!(wb.goal_seek(0, (2, 2), -4., (2, 1)).is_err());
        assert!((wb.model.get_cell_content(0, 2, 1).unwrap().parse::<f64>().unwrap() - y).abs() < 1e-9, "the old value comes back");
        assert!(wb.goal_seek(0, (1, 1), 1., (1, 2)).is_err());
        // A jump over the target is no solution; the input comes back.
        wb.model.set_user_input(0, 3, 1, "0").unwrap();
        wb.model.set_user_input(0, 3, 2, "=IF(A3<2,-1,1)").unwrap();
        wb.model.evaluate();
        assert!(wb.goal_seek(0, (3, 2), 0., (3, 1)).is_err());
        assert_eq!(wb.model.get_cell_content(0, 3, 1).unwrap(), "0");
        // A date whose format hides its time gets back exactly what it held.
        wb.model.set_user_input(0, 4, 1, "45292.5").unwrap();
        wb.model.update_range_style(&calc::expressions::types::Area { sheet: 0, row: 4, column: 1, width: 1, height: 1 }, "num_fmt", "yyyy-mm-dd").unwrap();
        wb.model.set_user_input(0, 4, 2, "=1").unwrap();
        wb.model.evaluate();
        assert!(wb.goal_seek(0, (4, 2), 2., (4, 1)).is_err());
        assert_eq!(wb.model.get_model().get_cell_value_by_index(0, 4, 1).unwrap(), CellValue::Number(45292.5));
        assert_eq!(wb.number_at(0, 3, 2), Some(-1.));
    }

    #[test]
    fn data_tables_take_input_values_and_keep_text_results() {
        let mut wb = Workbook::new("dt");
        // A1 = 10; B3 = A1*3; the input column holds a formula on A1 (A4 = A1+1).
        rows(&mut wb, &[&["10"], &[], &["", "=A1*3", "=TEXT(A1,\"000\")", "=\"=\"&A1"], &["=A1+1", "", "", ""]]);
        wb.model.evaluate();
        wb.create_data_table(0, (3, 1, 4, 4), None, Some((1, 1))).unwrap();
        let value = |wb: &Workbook, c| wb.model.get_model().get_cell_value_by_index(0, 4, c).unwrap();
        assert_eq!(value(&wb, 2), CellValue::Number(33.), "the input's value (11), not its formula");
        assert_eq!(value(&wb, 3), CellValue::String("011".into()));
        assert_eq!(value(&wb, 4), CellValue::String("=11".into()));
        assert!(!wb.model.get_cell_content(0, 4, 4).unwrap().starts_with("=1"));
        assert_eq!(wb.model.get_cell_content(0, 1, 1).unwrap(), "10", "the input comes back");
        // Refreshing again leaves the text results alone.
        wb.refresh_data_tables().unwrap();
        assert_eq!(value(&wb, 3), CellValue::String("011".into()));
        // An error result stays an error: SUM over it is an error too, not 0.
        let mut wb = Workbook::new("dt");
        rows(&mut wb, &[&["1"], &[], &["", "=1/A1"], &["0", ""], &["2", ""], &["", "=SUM(B4)"]]);
        wb.create_data_table(0, (3, 1, 5, 2), None, Some((1, 1))).unwrap();
        let m = wb.model.get_model();
        assert_eq!((m.get_cell_type(0, 4, 2).unwrap(), m.get_cell_type(0, 6, 2).unwrap()), (CellType::ErrorValue, CellType::ErrorValue));
        assert_eq!(m.get_cell_value_by_index(0, 5, 2).unwrap(), CellValue::Number(0.5));
    }

    /// A table made before the one it reads is filled after it: read by its
    /// formula, by its input values, through names, other formulas and sheets.
    #[test]
    fn data_tables_fill_after_the_tables_they_read() {
        // A1:B2 tries X1 in =X1*E2; D1:E2 gives E2, trying Y1 in =Y1*Z1.
        let mut wb = Workbook::new("two");
        cells(&mut wb, &[(0, 1, 24, "1"), (0, 1, 25, "1"), (0, 1, 26, "1"), (0, 2, 1, "2"), (0, 1, 2, "=X1*E2"), (0, 2, 4, "3"), (0, 1, 5, "=Y1*Z1")]);
        wb.create_data_table(0, (1, 1, 2, 2), None, Some((1, 24))).unwrap();
        wb.create_data_table(0, (1, 4, 2, 5), None, Some((1, 25))).unwrap();
        wb.refresh_data_tables().unwrap();
        assert_eq!((shown(&wb, 0, 2, 2), shown(&wb, 0, 2, 5)), ("6".into(), "3".into()));
        cells(&mut wb, &[(0, 1, 26, "2")]);
        wb.refresh_data_tables().unwrap();
        assert_eq!((shown(&wb, 0, 2, 2), shown(&wb, 0, 2, 5)), ("12".into(), "6".into()));
        cells(&mut wb, &[(0, 1, 26, "5")]);
        wb.recalc_sheet(0).unwrap();
        assert_eq!((shown(&wb, 0, 2, 2), shown(&wb, 0, 2, 5)), ("30".into(), "15".into()), "计算工作表 too");
        // What an input cell holds itself is not read: Y1 = B2 doesn't make a circle.
        cells(&mut wb, &[(0, 1, 25, "=B2"), (0, 1, 26, "1")]);
        wb.refresh_data_tables().unwrap();
        assert_eq!((shown(&wb, 0, 2, 2), shown(&wb, 0, 2, 5)), ("6".into(), "3".into()));

        // Each table's result is its input value times what `link` makes of the next one's.
        for link in ["=Sheet2!B2", "=SUM(Sheet2!B:B)-Sheet2!B1", "=Next", "=SUM(Sheet2!F2:F3)", "=INDIRECT(\"Sheet2!B2\")", "=OFFSET(Sheet2!A1,1,1)"] {
            let mut wb = Workbook::new("chain");
            wb.model.new_sheet().unwrap();
            wb.model.new_defined_name("Next", None, "Sheet2!$B$2").unwrap();
            // Sheet1 A1:B2 reads Sheet2 A1:B2 through `link`, which reads Sheet1 A5:B6 in its input value.
            cells(&mut wb, &[(0, 1, 10, "1"), (0, 1, 11, link), (0, 2, 1, "2"), (0, 1, 2, "=J1*K1"), (0, 6, 1, "5"), (0, 5, 2, "=J1*L1"), (0, 1, 12, "1"),
                (1, 1, 10, "1"), (1, 2, 1, "=Sheet1!B6+1"), (1, 1, 2, "=J1*10"), (1, 1, 6, "=SEQUENCE(3,1,0)*B2")]);
            wb.create_data_table(0, (1, 1, 2, 2), None, Some((1, 10))).unwrap();
            wb.create_data_table(1, (1, 1, 2, 2), None, Some((1, 10))).unwrap();
            wb.create_data_table(0, (5, 1, 6, 2), None, Some((1, 10))).unwrap();
            for l in [1, 3, 7] {
                cells(&mut wb, &[(0, 1, 12, &l.to_string())]);
                wb.refresh_data_tables().unwrap();
                let (last, mid) = (5 * l, (5 * l + 1) * 10);
                let first = 2 * if link.contains("F2") { 3 * mid } else { mid };
                assert_eq!([shown(&wb, 0, 6, 2), shown(&wb, 1, 2, 2), shown(&wb, 0, 2, 2)], [last, mid, first].map(|v| v.to_string()), "{link} {l}");
            }
        }

    }

    fn cells(wb: &mut Workbook, list: &[(u32, i32, i32, &str)]) { for &(s, r, c, v) in list { wb.model.set_user_input(s, r, c, v).unwrap(); } wb.model.evaluate(); }
    fn shown(wb: &Workbook, s: u32, r: i32, c: i32) -> String { wb.model.get_formatted_cell_value(s, r, c).unwrap() }

    /// A table whose tried values change another it reads: that one is filled
    /// for each of them, and shows its own results again afterwards.
    #[test]
    fn a_data_table_carries_the_tables_it_reads_along() {
        // D1:E3 tries Y1 in =Y1*X1; A1:B3 tries X1 and reads E2, in different ways.
        for (link, want) in [("=E2", [30, 60]), ("=SUM(E2:E3)", [70, 140]), ("=INDIRECT(\"E\"&2)", [30, 60]), ("=OFFSET(E1,X1/10,0)", [30, 80])] {
            let mut wb = Workbook::new("along");
            cells(&mut wb, &[(0, 1, 24, "1"), (0, 1, 25, "1"), (0, 2, 1, "10"), (0, 3, 1, "20"), (0, 1, 2, link), (0, 2, 4, "3"), (0, 3, 4, "4"), (0, 1, 5, "=Y1*X1")]);
            wb.create_data_table(0, (1, 4, 3, 5), None, Some((1, 25))).unwrap();
            wb.create_data_table(0, (1, 1, 3, 2), None, Some((1, 24))).unwrap();
            let all = |wb: &Workbook| [shown(wb, 0, 2, 2), shown(wb, 0, 3, 2), shown(wb, 0, 2, 5), shown(wb, 0, 3, 5)];
            let want = [want[0], want[1], 3, 4].map(|v: i32| v.to_string());
            assert_eq!(all(&wb), want, "{link}: as soon as it is made");
            wb.refresh_data_tables().unwrap();
            assert_eq!(all(&wb), want, "{link}");
            assert_eq!([(1, 24), (1, 25)].map(|(r, c)| wb.raw_input(0, r, c)), ["1", "1"]);
            wb.recalc_sheet(0).unwrap();
            assert_eq!(all(&wb), want, "{link}: 计算工作表");
            // Edits calculate at once again.
            wb.model.set_user_input(0, 1, 24, "2").unwrap();
            assert_eq!(shown(&wb, 0, 1, 5), "2");
        }
        // One input cell for both: the other table's input values follow it.
        let mut wb = Workbook::new("same");
        cells(&mut wb, &[(0, 1, 24, "1"), (0, 2, 1, "10"), (0, 1, 2, "=E2"), (0, 2, 4, "=X1+1"), (0, 1, 5, "=X1*2")]);
        for c in [1, 4] { wb.create_data_table(0, (1, c, 2, c + 1), None, Some((1, 24))).unwrap(); }
        wb.refresh_data_tables().unwrap();
        assert_eq!((shown(&wb, 0, 2, 2), shown(&wb, 0, 2, 5)), ("22".into(), "4".into()));
    }

    /// Tables that read each other are filled until they settle; a circle
    /// never does, keeps its results and is reported.
    #[test]
    fn data_tables_that_read_each_other_settle_or_stay() {
        for wrap in [|a: &str| a.to_string(), |a: &str| format!("INDIRECT(\"{a}\")")] {
            // B2 = E2 and E3 = B3, never the other way round.
            let mut wb = Workbook::new("both");
            cells(&mut wb, &[(0, 1, 10, "1"), (0, 1, 11, "7"), (0, 2, 1, "1"), (0, 3, 1, "2"), (0, 1, 2, &format!("=IF(J1=1,{}+1,K1)", wrap("E2"))), (0, 2, 4, "1"), (0, 3, 4, "2"), (0, 1, 5, &format!("=IF(J1=1,K1*10,{}+2)", wrap("B3")))]);
            for c in [1, 4] { wb.create_data_table(0, (1, c, 3, c + 1), None, Some((1, 10))).unwrap(); }
            for k in [7, 8] {
                cells(&mut wb, &[(0, 1, 11, &k.to_string())]);
                wb.refresh_data_tables().unwrap();
                assert_eq!([(2, 2), (3, 2), (2, 5), (3, 5)].map(|(r, c)| shown(&wb, 0, r, c)), [k * 10 + 1, k, k * 10, k + 2].map(|v| v.to_string()));
            }
            // D2 = F2 + 1 and F2 = D2 + 1; A1:B2 has nothing to do with it.
            let mut wb = Workbook::new("circle");
            cells(&mut wb, &[(0, 1, 10, "1"), (0, 2, 1, "1"), (0, 1, 2, "=J1*K1"), (0, 1, 11, "4"), (0, 2, 3, "1"), (0, 1, 4, &format!("=J1+{}", wrap("F2"))), (0, 2, 5, "1"), (0, 1, 6, &format!("=J1+{}", wrap("D2")))]);
            for c in [1, 3, 5] { wb.create_data_table(0, (1, c, 2, c + 1), None, Some((1, 10))).unwrap(); }
            let all = |wb: &Workbook| [2, 4, 6].map(|c| shown(wb, 0, 2, c));
            assert_eq!(all(&wb), ["4", "1", "2"]);
            cells(&mut wb, &[(0, 1, 11, "5")]);
            for _ in 0..2 {
                assert_eq!(wb.refresh_data_tables(), Err(CIRCLE.to_string()));
                assert_eq!(all(&wb), ["5", "1", "2"]);
            }
        }
    }

    /// Random tables on two sheets that read each other's results, in their
    /// formulas and input values, by reference, INDIRECT or OFFSET, made in any
    /// order: each result is what working it out from the definition gives.
    #[test]
    fn data_tables_agree_with_their_definition() {
        /// `n` + `x`·inputs + the results (table, row) `of` others.
        #[derive(Default)]
        struct Sum { n: i64, x: [i64; 4], of: Vec<(usize, usize)> }
        struct T { input: usize, heads: [Sum; 2], formula: Sum }
        fn sum(ts: &[T], s: &Sum, env: [i64; 4]) -> i64 { s.n + (0..4).map(|k| s.x[k] * env[k]).sum::<i64>() + s.of.iter().map(|&(t, row)| result(ts, t, row, env)).sum::<i64>() }
        fn result(ts: &[T], t: usize, row: usize, env: [i64; 4]) -> i64 {
            let mut tried = env;
            tried[ts[t].input] = sum(ts, &ts[t].heads[row], env);
            sum(ts, &ts[t].formula, tried)
        }
        // Inputs 0 and 1 are X20 and Y20 of Sheet1, 2 and 3 of Sheet2; a table sits on its input's sheet.
        let place = |ts: &[T], t: usize| (ts[t].input as u32 / 2, 1, 1 + 3 * t as i32);
        for seed in 0..150u64 {
            let mut state = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
            let mut roll = |n: u64| { state ^= state << 13; state ^= state >> 7; state ^= state << 17; (state >> 20) % n };
            let count = 2 + roll(3) as usize;
            let mut ts: Vec<T> = vec![];
            for t in 0..count {
                let mut any = |others: u64| {
                    let mut s = Sum { n: roll(5) as i64, ..Default::default() };
                    for x in &mut s.x { if roll(3) == 0 { *x = 1 + roll(2) as i64; } }
                    if t > 0 { for _ in 0..roll(others) { s.of.push((roll(t as u64) as usize, roll(2) as usize)); } }
                    s
                };
                let (formula, heads) = (any(3), [any(2), any(2)]);
                ts.push(T { input: roll(4) as usize, heads, formula });
            }
            let mut wb = Workbook::new("random");
            wb.model.new_sheet().unwrap();
            let mut write = |s: &Sum| {
                let mut f = format!("={}", s.n);
                for (k, x) in s.x.iter().enumerate().filter(|x| *x.1 != 0) { f += &format!("+{x}*Sheet{}!{}20", k / 2 + 1, ["X", "Y"][k % 2]); }
                for &(t, row) in &s.of {
                    let (sheet, _, c) = place(&ts, t);
                    let cell = format!("Sheet{}!{}{}", sheet + 1, column_name(c + 1), row + 2);
                    f += &match roll(4) { 0 => format!("+INDIRECT(\"{cell}\")"), 1 => format!("+OFFSET(Sheet{}!Z1,{},{})", sheet + 1, row + 1, c + 1 - 26), _ => format!("+{cell}") };
                }
                f
            };
            for (t, table) in ts.iter().enumerate() {
                let (sheet, r, c) = place(&ts, t);
                cells(&mut wb, &[(sheet, r, c + 1, &write(&table.formula)), (sheet, r + 1, c, &write(&table.heads[0])), (sheet, r + 2, c, &write(&table.heads[1]))]);
            }
            let mut order: Vec<usize> = (0..count).collect();
            for i in (1..count).rev() { order.swap(i, roll(i as u64 + 1) as usize); }
            for t in order { let (s, r, c) = place(&ts, t); wb.create_data_table(s, (r, c, r + 2, c + 1), None, Some((20, 24 + ts[t].input as i32 % 2))).unwrap(); }
            for env in [[1, 2, 3, 4], [5, 0, 2, 7]] {
                for (k, v) in env.iter().enumerate() { wb.model.set_user_input(k as u32 / 2, 20, 24 + k as i32 % 2, &v.to_string()).unwrap(); }
                wb.refresh_data_tables().unwrap();
                for t in 0..count {
                    let (s, r, c) = place(&ts, t);
                    for row in 0..2 { assert_eq!(wb.number_at(s, r + 1 + row as i32, c + 1), Some(result(&ts, t, row, env) as f64), "seed {seed}, table {t}, row {row}, {env:?}"); }
                }
            }
        }
    }

    /// B2 lies under the merged B1:B2, so it can't be tried out: A1 keeps its
    /// value, no table stays behind, and a corrected request works.
    #[test]
    fn a_refused_data_table_changes_nothing() {
        let area = |row, column, width, height| calc::expressions::types::Area { sheet: 0, row, column, width, height };
        let all = |wb: &Workbook| (1..=8).flat_map(|r| (1..=5).map(move |c| (r, c))).map(|(r, c)| (wb.model.get_cell_content(0, r, c).unwrap(), wb.model.get_formatted_cell_value(0, r, c).unwrap())).collect::<Vec<_>>();
        let book = || {
            let mut wb = Workbook::new("dt");
            rows(&mut wb, &[&["3", "4"], &[], &["", "", "=A1*B1", "7"], &["", "", "5", ""]]);
            wb.model.merge_cells(&area(1, 2, 1, 2)).unwrap();
            wb
        };
        let (merged, array) = (Err(crate::tools::MERGED.to_string()), Err(crate::tools::ARRAY.to_string()));
        let mut wb = book();
        let before = all(&wb);
        assert_eq!(wb.create_data_table(0, (3, 3, 4, 4), Some((1, 1)), Some((2, 2))), merged);
        assert_eq!((all(&wb), wb.has_data_tables()), (before.clone(), false));
        wb.create_data_table(0, (3, 3, 4, 4), Some((1, 1)), Some((1, 2))).unwrap();
        assert_eq!((wb.model.get_formatted_cell_value(0, 4, 4).unwrap(), wb.model.get_cell_content(0, 1, 1).unwrap()), ("35".into(), "3".into()));
        // A result cell under a merged cell, a value an array gives as input.
        let mut wb = book();
        wb.model.merge_cells(&area(4, 4, 2, 1)).unwrap();
        wb.model.set_user_input(0, 6, 1, "=SEQUENCE(3)").unwrap();
        wb.model.evaluate();
        let before = all(&wb);
        assert_eq!(wb.create_data_table(0, (3, 3, 4, 5), Some((1, 1)), Some((1, 2))), merged);
        assert_eq!(wb.create_data_table(0, (3, 3, 4, 4), Some((1, 1)), Some((7, 1))), array);
        assert_eq!(wb.goal_seek(0, (3, 3), 24., (2, 2)).map(|_| ()), merged);
        assert_eq!(wb.goal_seek(0, (3, 3), 24., (7, 1)).map(|_| ()), array);
        assert_eq!((all(&wb), wb.has_data_tables()), (before, false));
        // An input cell merged away later: that table stays as it is, the next follows.
        let mut wb = Workbook::new("later");
        rows(&mut wb, &[&["2", "", "3"], &["", "=A1*10", "", "=C1*10"], &["4", "", "5", ""]]);
        wb.create_data_table(0, (2, 1, 3, 2), None, Some((1, 1))).unwrap();
        wb.create_data_table(0, (2, 3, 3, 4), None, Some((1, 3))).unwrap();
        let shown = |wb: &Workbook| [(3, 2), (3, 4)].map(|(r, c)| wb.model.get_formatted_cell_value(0, r, c).unwrap());
        assert_eq!(shown(&wb), ["40", "50"]);
        wb.model.set_user_input(0, 1, 1, "").unwrap();
        wb.x.sheet_mut("Sheet1").data_tables[0].col_input = Some((1, 2));
        wb.model.merge_cells(&area(1, 1, 2, 1)).unwrap();
        for (r, c, v) in [(3, 1, "6"), (3, 3, "7")] { wb.model.set_user_input(0, r, c, v).unwrap(); }
        assert_eq!(wb.refresh_data_tables(), merged);
        assert_eq!(shown(&wb), ["40", "70"]);
    }

    /// Copied records replace the cells they take and no others; a shorter
    /// result leaves none of the last one's records below it.
    #[test]
    fn copied_records_only_replace_the_cells_they_take() {
        let mut wb = Workbook::new("adv");
        rows(&mut wb, &[&["地区", "金额", ""], &["东", "10"], &["西", "20"], &["东", "30"], &["东", "40"], &["北", "5"], &[], &["地区"], &["西"]]);
        for (r, c, v) in [(1, 5, "旧"), (3, 5, "别动"), (6, 6, "=1+1"), (3, 7, "旁边")] { wb.model.set_user_input(0, r, c, v).unwrap(); }
        let shown = |wb: &Workbook| (1..=6).map(|r| (5..=7).map(|c| wb.model.get_cell_content(0, r, c).unwrap()).collect::<Vec<_>>().join("|")).collect::<Vec<_>>();
        let run = |wb: &mut Workbook, region: &str, list: Rect| { wb.model.set_user_input(0, 9, 1, region).unwrap(); wb.advanced_filter(0, list, (0, (8, 1, 9, 1)), Some((0, 1, 5)), false).unwrap() };
        assert_eq!(run(&mut wb, "西", (1, 1, 6, 2)), 1);
        assert_eq!(shown(&wb), ["地区|金额|", "西|20|", "别动||旁边", "||", "||", "|=1+1|"]);
        // Three records, one of them changed by hand, then one again.
        assert_eq!(run(&mut wb, "东", (1, 1, 6, 2)), 3);
        assert_eq!(shown(&wb), ["地区|金额|", "东|10|", "东|30|旁边", "东|40|", "||", "|=1+1|"]);
        wb.model.set_user_input(0, 4, 6, "41").unwrap();
        assert_eq!(run(&mut wb, "西", (1, 1, 6, 2)), 1);
        assert_eq!(shown(&wb), ["地区|金额|", "西|20|", "||旁边", "东|41|", "||", "|=1+1|"]);
        // A narrower list: the last copy's other column goes with it.
        assert_eq!(run(&mut wb, "北", (1, 1, 6, 1)), 1);
        assert_eq!(shown(&wb), ["地区||", "北||", "||旁边", "东|41|", "||", "|=1+1|"]);
        // Above the list with room for the records found, not for all of them.
        let mut wb = Workbook::new("above");
        rows(&mut wb, &[&[], &[], &[], &["地区"], &["东"], &["西"], &["东"], &[], &["地区"], &["西"]]);
        assert_eq!(wb.advanced_filter(0, (4, 1, 7, 1), (0, (9, 1, 10, 1)), Some((0, 1, 1)), false), Ok(1));
        assert_eq!((1..=7).map(|r| wb.model.get_cell_content(0, r, 1).unwrap()).collect::<Vec<_>>(), ["地区", "西", "", "地区", "东", "西", "东"]);
    }

    /// Records copied onto merged cells: what the clearing took comes back.
    #[test]
    fn a_refused_copy_of_records_changes_nothing() {
        let mut wb = Workbook::new("adv");
        rows(&mut wb, &[&["地区", "金额", "", "旧", "数据"], &["东", "10", "", "留", ""], &["西", "20", "", "", ""], &["地区"], &["东"]]);
        wb.model.merge_cells(&calc::expressions::types::Area { sheet: 0, row: 2, column: 4, width: 2, height: 1 }).unwrap();
        wb.select((2, 1), (3, 2));
        let all = |wb: &Workbook| ((1..=6).flat_map(|r| (1..=6).map(move |c| wb.model.get_cell_content(0, r, c).unwrap())).collect::<Vec<_>>(), wb.selection(), wb.model.get_merged_cells(0).unwrap().len());
        let before = all(&wb);
        assert!(wb.advanced_filter(0, (1, 1, 3, 2), (0, (4, 1, 5, 1)), Some((0, 1, 4)), false).unwrap_err().contains("merged cell"));
        assert_eq!(all(&wb), before);
        assert_eq!(wb.advanced_filter(0, (1, 1, 3, 2), (0, (4, 1, 5, 1)), Some((0, 1, 7)), false), Ok(1));
    }

    #[test]
    fn data_tables_fill_refresh_and_round_trip() {
        let mut wb = Workbook::new("dt");
        // Rate in A1, amount in A2, formula =A1*A2; a column table and a 2-D table.
        rows(&mut wb, &[&["0.1", "1000"], &["", ""], &["", "=A1*B1"], &["0.05", ""], &["0.2", ""], &[], &["=A1*B1", "100", "200"], &["0.5", "", ""], &["2", "", ""]]);
        wb.create_data_table(0, (3, 1, 5, 2), None, Some((1, 1))).unwrap();
        assert_eq!((wb.model.get_formatted_cell_value(0, 4, 2).unwrap(), wb.model.get_formatted_cell_value(0, 5, 2).unwrap()), ("50".into(), "200".into()));
        assert_eq!(wb.model.get_cell_content(0, 1, 1).unwrap(), "0.1");
        wb.create_data_table(0, (7, 1, 9, 3), Some((1, 2)), Some((1, 1))).unwrap();
        assert_eq!((8..=9).flat_map(|r| (2..=3).map(move |c| (r, c))).map(|(r, c)| wb.model.get_formatted_cell_value(0, r, c).unwrap()).collect::<Vec<_>>(), ["50", "100", "200", "400"]);
        assert!(wb.data_table_at(0, 9, 3).is_some() && wb.data_table_at(0, 7, 1).is_none());
        assert!(wb.create_data_table(0, (3, 1, 5, 2), None, Some((1, 1))).is_err());
        // Inputs change: refresh.
        wb.model.set_user_input(0, 1, 2, "10").unwrap();
        wb.refresh_data_tables().unwrap();
        assert_eq!(wb.model.get_formatted_cell_value(0, 4, 2).unwrap(), "0.5");
        let bytes = wb.save(FileKind::Xlsx).unwrap();
        let xml = Package::read(&bytes).unwrap().text("xl/worksheets/sheet1.xml").unwrap();
        assert!(xml.contains("<f t=\"dataTable\" ref=\"B4:B5\" dt2D=\"0\" dtr=\"0\" r1=\"A1\"/>"), "{xml}");
        assert!(xml.contains("<f t=\"dataTable\" ref=\"B8:C9\" dt2D=\"1\" dtr=\"1\" r1=\"B1\" r2=\"A1\"/>"));
        // Written in single quotes they are the same tables.
        let mut pkg = Package::read(&bytes).unwrap();
        let mut single = xml.clone();
        for tag in ["B4:B5", "B8:C9"] { let at = single.find(&format!("<f t=\"dataTable\" ref=\"{tag}")).unwrap(); let end = at + single[at..].find('>').unwrap(); let to = single[at..end].replace('"', "'"); single.replace_range(at..end, &to); }
        assert_eq!((read_sheet(&single), strip(&single)), (read_sheet(&xml), strip(&xml)));
        for (from, to) in [("<f t=\"dataTable\" ref=\"B4:B5\"", "<f t='dataTable' ref='B4:B5'"), ("<f t=\"dataTable\" ref=\"B8:C9\"", "<f t='dataTable' ref='B8:C9'")] { pkg.put("xl/worksheets/sheet1.xml", pkg.text("xl/worksheets/sheet1.xml").unwrap().replace(from, to), None); }
        assert_eq!(Workbook::open(&pkg.write(), FileKind::Xlsx, "dt").unwrap().x.sheets.get("Sheet1").unwrap().data_tables, wb.x.sheets.get("Sheet1").unwrap().data_tables);
        let mut back = Workbook::open(&bytes, FileKind::Xlsx, "dt").unwrap();
        assert_eq!(back.x.sheets.get("Sheet1").unwrap().data_tables, wb.x.sheets.get("Sheet1").unwrap().data_tables);
        assert_eq!((back.model.get_formatted_cell_value(0, 5, 2).unwrap(), back.model.get_formatted_cell_value(0, 9, 3).unwrap()), ("2".into(), "400".into()));
        back.model.set_user_input(0, 1, 2, "1").unwrap();
        back.refresh_data_tables().unwrap();
        assert_eq!(back.model.get_formatted_cell_value(0, 5, 2).unwrap(), "0.2");
        assert!(back.compatibility_report(FileKind::Xls).issues.iter().any(|i| i.code == "sheet.data-table"));
        // Rows inserted above move both tables and their inputs; inside one, it goes.
        let mut list = back.x.sheets.get("Sheet1").unwrap().data_tables.clone();
        shift(&mut list, true, 1, 2);
        assert_eq!(list[0], DataTable { range: (6, 2, 7, 2), row_input: None, col_input: Some((3, 1)) });
        shift(&mut list, true, 7, 1);
        assert_eq!(list.len(), 1);
    }
}
