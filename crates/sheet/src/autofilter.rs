//! Worksheet-level `<autoFilter>`: IronCalc does not model it, so the
//! workbook keeps a per-sheet copy, injects it into the saved sheet XML
//! (see [`crate::preserve`]) and applies the hidden-row flags itself.

use pureoffice_opc::{Package, esc};
use quick_xml::Reader;
use quick_xml::events::Event;
use std::collections::HashSet;

/// A comparison inside `<customFilters>`.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Cmp {
    Eq,
    Ne,
    Gt,
    Ge,
    Lt,
    Le,
}

/// One `<filterColumn>` (a condition on the column `col` right of the
/// filter's left edge).
#[derive(Clone, Debug)]
pub enum FilterCol {
    /// `<filters>`: shown values as formatted text; `""` is the blank row.
    Values { col: u32, values: HashSet<String> },
    /// `<customFilters>` with a single comparison.
    Custom { col: u32, op: Cmp, val: String },
    /// Anything we don't evaluate (top10, dynamic, color, date groups …):
    /// kept verbatim so saving loses nothing. Rows stay shown.
    Raw(String),
}

#[derive(Clone, Debug, Default)]
pub struct AutoFilter {
    /// `ref` attribute: `(r1, c1, r2, c2)`; row 1 is the header.
    pub range: (i32, i32, i32, i32),
    pub cols: Vec<FilterCol>,
}

impl AutoFilter {
    /// The filter applied to absolute column `col`, if any.
    pub fn on(&self, col: i32) -> Option<&FilterCol> {
        let id = col - self.range.1;
        self.cols.iter().find(|f| f.col() as i32 == id)
    }

    /// Does a header cell of `col` show a filtered (not just filterable) arrow?
    pub fn filters_column(&self, col: i32) -> bool {
        matches!(self.on(col), Some(FilterCol::Values { .. } | FilterCol::Custom { .. }))
    }
}

impl FilterCol {
    pub fn col(&self) -> u32 {
        match self {
            FilterCol::Values { col, .. } | FilterCol::Custom { col, .. } => *col,
            FilterCol::Raw(f) => attrs(f).into_iter().find(|(k, _)| k == "colId").and_then(|(_, v)| v.parse().ok()).unwrap_or(u32::MAX),
        }
    }
}

/// `A1`-style reference → (row, col), 1-based; `$` ok.
pub fn cell_ref(s: &str) -> Option<(i32, i32)> {
    let s = s.replace('$', "");
    let p = s.bytes().position(|b| b.is_ascii_digit())?;
    let mut c = 0i32;
    for b in s[..p].bytes() {
        if !b.is_ascii_uppercase() {
            return None;
        }
        c = c * 26 + (b - b'A' + 1) as i32;
    }
    let r: i32 = s[p..].parse().ok()?;
    Some((r, c))
}

/// `A1:C7` (or a single cell) → (r1, c1, r2, c2).
pub fn ref_range(s: &str) -> Option<(i32, i32, i32, i32)> {
    let (a, b) = s.split_once(':').unwrap_or((s, s));
    let (r1, c1) = cell_ref(a.trim())?;
    let (r2, c2) = cell_ref(b.trim())?;
    Some((r1.min(r2), c1.min(c2), r1.max(r2), c1.max(c2)))
}

/// Attributes of an element's start tag as (name, value).
fn attrs(tag: &str) -> Vec<(String, String)> {
    let mut r = Reader::from_str(tag);
    let (Ok(Event::Start(e)) | Ok(Event::Empty(e))) = r.read_event() else { return vec![] };
    e.attributes().flatten().map(|a| (String::from_utf8_lossy(a.key.as_ref()).into_owned(), a.unescape_value().map(|v| v.into_owned()).unwrap_or_default())).collect()
}

/// Direct children of `xml`'s root element: (name, element span).
/// The first element is the root (depth 1); its children are depth 2.
fn elements(xml: &str) -> Vec<(String, (usize, usize))> {
    let mut r = Reader::from_str(xml);
    let mut out = vec![];
    let mut depth = 0usize;
    let mut open: Option<(String, usize)> = None;
    loop {
        let at = r.buffer_position() as usize;
        match r.read_event() {
            Ok(Event::Start(e)) => {
                depth += 1;
                if depth == 2 {
                    open = Some((String::from_utf8_lossy(e.local_name().as_ref()).into_owned(), at));
                }
            }
            Ok(Event::Empty(e)) => {
                if depth == 1 {
                    out.push((String::from_utf8_lossy(e.local_name().as_ref()).into_owned(), (at, r.buffer_position() as usize)));
                }
            }
            Ok(Event::End(_)) => {
                if depth == 2 && let Some((name, start)) = open.take() {
                    out.push((name, (start, r.buffer_position() as usize)));
                }
                depth = depth.saturating_sub(1);
            }
            Ok(Event::Eof) | Err(_) => break,
            _ => {}
        }
    }
    out
}

/// Direct children of `xml`'s root: (name, attrs, element text).
fn kids(xml: &str) -> Vec<(String, Vec<(String, String)>, String)> {
    elements(xml)
        .into_iter()
        .map(|(name, (s, e))| {
            let frag = &xml[s..e];
            (name, attrs(frag), frag.to_string())
        })
        .collect()
}

/// The `<autoFilter>` element of a worksheet part, if present.
pub fn parse(sheet_xml: &str) -> Option<AutoFilter> {
    let (_, _, frag) = kids(sheet_xml).into_iter().find(|(n, ..)| n.as_str() == "autoFilter")?;
    let at = attrs(&frag);
    let range = ref_range(&at.iter().find(|(k, _)| k.as_str() == "ref").map(|(_, v)| v.clone()).unwrap_or_default())?;
    let mut f = AutoFilter { range, cols: vec![] };
    for (name, at, frag) in kids(&frag) {
        if name != "filterColumn" {
            continue;
        }
        let col = at.iter().find(|(k, _)| k.as_str() == "colId").and_then(|(_, v)| v.parse().ok());
        let inner = kids(&frag);
        let filters = inner.iter().find(|(n, ..)| n.as_str() == "filters");
        let custom = inner.iter().find(|(n, ..)| n.as_str() == "customFilters");
        match (col, filters, custom) {
            (Some(c), Some((_, fa, ffrag)), None) if inner.iter().all(|(n, ..)| n.as_str() == "filters") => {
                let kids_f = kids(ffrag);
                let mut values: HashSet<String> = kids_f.iter().filter(|(n, ..)| n.as_str() == "filter").filter_map(|(_, a, _)| a.iter().find(|(k, _)| k.as_str() == "val").map(|(_, v)| v.clone())).collect();
                if fa.iter().any(|(k, _)| k.as_str() == "blank") {
                    values.insert(String::new());
                }
                if kids_f.iter().any(|(n, ..)| n.as_str() != "filter") {
                    f.cols.push(FilterCol::Raw(frag));
                } else {
                    f.cols.push(FilterCol::Values { col: c, values });
                }
            }
            (Some(c), None, Some((_, _, cfrag))) if inner.iter().all(|(n, ..)| n.as_str() == "customFilters") => {
                let cs = kids(cfrag);
                if cs.len() == 1 && cs[0].0 == "customFilter" {
                    let a = &cs[0].1;
                    let op = match a.iter().find(|(k, _)| k.as_str() == "operator").map(|(_, v)| v.as_str()).unwrap_or("equal") {
                        "lessThan" => Cmp::Lt,
                        "lessThanOrEqual" => Cmp::Le,
                        "greaterThan" => Cmp::Gt,
                        "greaterThanOrEqual" => Cmp::Ge,
                        "notEqual" => Cmp::Ne,
                        _ => Cmp::Eq,
                    };
                    let val = a.iter().find(|(k, _)| k.as_str() == "val").map(|(_, v)| v.clone()).unwrap_or_default();
                    f.cols.push(FilterCol::Custom { col: c, op, val });
                } else {
                    f.cols.push(FilterCol::Raw(frag));
                }
            }
            _ => f.cols.push(FilterCol::Raw(frag)),
        }
    }
    Some(f)
}

/// `<autoFilter …/>` for `f`, or `None` when it filters nothing meaningful.
pub fn to_xml(f: &AutoFilter) -> Option<String> {
    let (r1, c1, r2, c2) = f.range;
    if r2 <= r1 || c2 < c1 {
        return None;
    }
    let sqref = format!("{}{}:{}{}", crate::column_name(c1), r1, crate::column_name(c2), r2);
    let mut s = format!(r#"<autoFilter ref="{sqref}">"#);
    for col in &f.cols {
        match col {
            FilterCol::Values { col, values } => {
                let mut v: Vec<&String> = values.iter().collect();
                v.sort();
                let blank = v.iter().any(|x| x.is_empty());
                s.push_str(&format!(r#"<filterColumn colId="{col}"><filters{}>"#, if blank { r#" blank="1""# } else { "" }));
                for val in v.iter().filter(|x| !x.is_empty()) {
                    s.push_str(&format!(r#"<filter val="{}"/>"#, esc(val)));
                }
                s.push_str("</filters></filterColumn>");
            }
            FilterCol::Custom { col, op, val } => {
                let o = match op {
                    Cmp::Eq => "equal",
                    Cmp::Ne => "notEqual",
                    Cmp::Gt => "greaterThan",
                    Cmp::Ge => "greaterThanOrEqual",
                    Cmp::Lt => "lessThan",
                    Cmp::Le => "lessThanOrEqual",
                };
                s.push_str(&format!(r#"<filterColumn colId="{col}"><customFilters><customFilter operator="{o}" val="{}"/></customFilters></filterColumn>"#, esc(val)));
            }
            FilterCol::Raw(frag) => s.push_str(frag),
        }
    }
    s.push_str("</autoFilter>");
    Some(s)
}

/// Does a cell showing `shown` (formatted) with raw content `raw` pass `f`?
fn passes(f: &FilterCol, shown: &str, raw: &str) -> bool {
    match f {
        FilterCol::Values { values, .. } => values.contains(shown),
        FilterCol::Custom { op, val, .. } => {
            use std::cmp::Ordering::*;
            let ord = match (raw.parse::<f64>(), val.parse::<f64>()) {
                (Ok(a), Ok(b)) => a.partial_cmp(&b),
                _ => Some(shown.cmp(val)),
            };
            matches!((op, ord), (Cmp::Eq, Some(Equal)) | (Cmp::Gt, Some(Greater)) | (Cmp::Ne, Some(Less | Greater)) | (Cmp::Ge, Some(Greater | Equal)) | (Cmp::Le, Some(Less | Equal)) | (Cmp::Lt, Some(Less)))
        }
        FilterCol::Raw(_) => true,
    }
}

impl crate::Workbook {
    /// The current region of (row, col): the contiguous block of non-empty
    /// cells containing it, clamped to the used range.
    pub fn region(&self, sheet: u32, row: i32, col: i32) -> (i32, i32, i32, i32) {
        let (ur, uc) = self.used(sheet);
        if ur == 0 || uc == 0 {
            return (row, col, row, col);
        }
        let empty = |r: i32, c: i32| self.model.get_cell_content(sheet, r, c).map(|v| v.is_empty()).unwrap_or(true);
        let (mut r1, mut c1, mut r2, mut c2) = (row, col, row, col);
        loop {
            let (pr, pc, nr, nc) = (r1, c1, r2, c2);
            while r1 > 1 && (c1..=c2).any(|c| !empty(r1 - 1, c)) {
                r1 -= 1;
            }
            while r2 < ur && (c1..=c2).any(|c| !empty(r2 + 1, c)) {
                r2 += 1;
            }
            while c1 > 1 && (r1..=r2).any(|r| !empty(r, c1 - 1)) {
                c1 -= 1;
            }
            while c2 < uc && (r1..=r2).any(|r| !empty(r, c2 + 1)) {
                c2 += 1;
            }
            if (r1, c1, r2, c2) == (pr, pc, nr, nc) {
                return (r1, c1, r2, c2);
            }
        }
    }

    /// The sheet's filter, if it has one.
    pub fn auto_filter(&self, sheet: u32) -> Option<&AutoFilter> {
        self.filters.get(self.sheet_name(sheet).as_ref()?)
    }

    /// Toggle 筛选: inside an existing filter removes it and unhides the
    /// rows; otherwise the current region gets a filter (top row = header).
    /// Errors when the region is a single row.
    pub fn toggle_filter(&mut self) -> Result<bool, String> {
        let sheet = self.model.get_selected_sheet();
        let Some(name) = self.sheet_name(sheet).as_ref().cloned() else { return Ok(false) };
        let (_, r, c) = self.model.get_selected_cell();
        if let Some(f) = self.filters.get(&name)
            && r >= f.range.0
            && r <= f.range.2
            && c >= f.range.1
            && c <= f.range.3
        {
            self.filters.remove(&name);
            let (ur, _) = self.used(sheet);
            let hidden: Vec<i32> = (1..=ur).filter(|&r| self.model.get_model().is_row_hidden(sheet, r).unwrap_or(false)).collect();
            for r in hidden {
                self.model.set_rows_hidden(sheet, r, r, false)?;
            }
            return Ok(false);
        }
        let (r1, c1, r2, c2) = self.region(sheet, r, c);
        if r2 <= r1 {
            return Err("no table at the selection".into());
        }
        self.filters.insert(name, AutoFilter { range: (r1, c1, r2, c2), cols: vec![] });
        Ok(true)
    }

    /// Replace (or clear, with `None`) the value filter on column `col`,
    /// then hide the data rows that fail.
    pub fn filter_values(&mut self, col: i32, values: Option<HashSet<String>>) -> Result<(), String> {
        let sheet = self.model.get_selected_sheet();
        let Some(name) = self.sheet_name(sheet).as_ref().cloned() else { return Ok(()) };
        let Some(f) = self.filters.get_mut(&name) else { return Ok(()) };
        let id = (col - f.range.1).max(0) as u32;
        f.cols.retain(|x| x.col() != id);
        if let Some(v) = values {
            f.cols.push(FilterCol::Values { col: id, values: v });
        }
        self.apply_filter(sheet)
    }

    /// A `<customFilters>` comparison on `col` (or `None` to clear it).
    pub fn filter_custom(&mut self, col: i32, cond: Option<(Cmp, String)>) -> Result<(), String> {
        let sheet = self.model.get_selected_sheet();
        let Some(name) = self.sheet_name(sheet).as_ref().cloned() else { return Ok(()) };
        let Some(f) = self.filters.get_mut(&name) else { return Ok(()) };
        let id = (col - f.range.1).max(0) as u32;
        f.cols.retain(|x| x.col() != id);
        if let Some((op, val)) = cond {
            f.cols.push(FilterCol::Custom { col: id, op, val });
        }
        self.apply_filter(sheet)
    }

    /// Re-hide the rows of `sheet`'s filter ranges.
    fn apply_filter(&mut self, sheet: u32) -> Result<(), String> {
        let name = self.sheet_name(sheet);
        let Some(name) = name.as_ref() else { return Ok(()) };
        let Some(f) = self.filters.get(name).cloned() else { return Ok(()) };
        let (r1, c1, r2, _) = f.range;
        for r in r1 + 1..=r2 {
            let show = f.cols.iter().all(|fc| {
                let c = c1 + fc.col() as i32;
                let shown = self.model.get_formatted_cell_value(sheet, r, c).unwrap_or_default();
                let raw = self.model.get_cell_content(sheet, r, c).unwrap_or_default();
                passes(fc, &shown, &raw)
            });
            self.model.set_rows_hidden(sheet, r, r, !show)?;
        }
        Ok(())
    }

    /// The distinct formatted values of a filter column's data rows,
    /// text-sorted with blanks ("") last.
    pub fn filter_column_values(&self, col: i32) -> Vec<String> {
        let sheet = self.model.get_selected_sheet();
        let Some(f) = self.auto_filter(sheet) else { return vec![] };
        let mut seen = HashSet::new();
        let mut v = vec![];
        for r in f.range.0 + 1..=f.range.2 {
            let s = self.model.get_formatted_cell_value(sheet, r, col).unwrap_or_default();
            if seen.insert(s.clone()) {
                v.push(s);
            }
        }
        v.sort_by(|a, b| (a.is_empty(), a).cmp(&(b.is_empty(), b)));
        v
    }

    /// Sort the sheet's filter range by `col`, keeping the header on top.
    /// Hidden (filtered-out) rows stay where they are, like Excel.
    pub fn sort_filter_col(&mut self, col: i32, desc: bool) -> Result<(), String> {
        let sheet = self.model.get_selected_sheet();
        let Some(name) = self.sheet_name(sheet).as_ref().cloned() else { return Err("no filter".into()) };
        let Some(f) = self.filters.get(&name).cloned() else { return Err("no filter".into()) };
        let (r1, c1, r2, c2) = f.range;
        self.sort_rows(sheet, r1 + 1, r2, c1, c2, col, desc, true)?;
        self.apply_filter(sheet)
    }

    /// Sort `r1..=r2` across `c1..=c2` by column `key` (1-based): blanks
    /// last either way, numbers before text before booleans. With
    /// `visible_only` the hidden rows keep their seats (filtered sort).
    pub fn sort_rows(&mut self, sheet: u32, r1: i32, r2: i32, c1: i32, c2: i32, key: i32, desc: bool, visible_only: bool) -> Result<(), String> {
        if r2 <= r1 {
            return Ok(());
        }
        let m = &self.model;
        let seat_hidden: Vec<bool> = (r1..=r2).map(|r| m.get_model().is_row_hidden(sheet, r).unwrap_or(false)).collect();
        let mut rows: Vec<(crate::calc::cell::CellValue, Vec<std::string::String>, bool)> = (r1..=r2)
            .enumerate()
            .map(|(i, r)| (m.get_model().get_cell_value_by_index(sheet, r, key).unwrap_or(crate::calc::cell::CellValue::None), (c1..=c2).map(|c| m.get_cell_content(sheet, r, c).unwrap_or_default()).collect(), seat_hidden[i]))
            .collect();
        use crate::calc::cell::CellValue::*;
        let rank = |v: &crate::calc::cell::CellValue| match v { Number(_) => 0, String(_) => 1, Boolean(_) => 2, None => 3 };
        rows.sort_by(|a, b| {
            let o = match (&a.0, &b.0) {
                (Number(x), Number(y)) => x.total_cmp(y),
                (String(x), String(y)) => x.cmp(y),
                (x, y) => rank(x).cmp(&rank(y)),
            };
            if matches!(a.0, None) || matches!(b.0, None) { o } else if desc { o.reverse() } else { o }
        });
        // With visible_only the sorted visible rows fill the visible seats in
        // order; hidden rows are left alone.
        let mut writes: Vec<(i32, Vec<std::string::String>)> = vec![];
        let mut it = rows.iter().filter(|r| !visible_only || !r.2);
        for (i, r) in (r1..=r2).enumerate() {
            if visible_only && seat_hidden[i] {
                continue;
            }
            if let Some((_, cells, _)) = it.next() {
                writes.push((r, cells.clone()));
            }
        }
        self.model.pause_evaluation();
        for (r, cells) in writes {
            for (j, v) in cells.iter().enumerate() {
                let _ = self.model.set_user_input(sheet, r, c1 + j as i32, v);
            }
        }
        self.model.resume_evaluation();
        self.model.evaluate();
        Ok(())
    }
}

/// Inject each sheet's filter into `pkg` after [`crate::preserve::merge`]:
/// IronCalc writes none, and the original's may be stale (range changed,
/// sheet renamed, filter removed). Sheets are matched by name.
pub fn apply(pkg: &mut Package, wb: &crate::Workbook) {
    let Some(main) = pkg.main_part() else { return };
    for (name, part) in crate::preserve::sheet_parts(pkg, &main) {
        let Some(xml) = pkg.text(&part) else { continue };
        let frag = wb.filters.get(&name).and_then(to_xml);
        let next = crate::preserve::set_child(&xml, "autoFilter", crate::preserve::SHEET_ORDER, frag.as_deref());
        if next != xml {
            pkg.put(&part, next, None);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Workbook;
    use pureoffice_opc::FileKind;

    #[test]
    fn cell_refs() {
        assert_eq!(cell_ref("$B$7"), Some((7, 2)));
        assert_eq!(ref_range("A1:D9"), Some((1, 1, 9, 4)));
        assert_eq!(ref_range("B2"), Some((2, 2, 2, 2)));
    }

    #[test]
    fn parse_filter() {
        let x = r##"<worksheet xmlns="x"><sheetData/><autoFilter ref="A2:B5"><filterColumn colId="0"><filters><filter val="a"/><filter val="b"/></filters></filterColumn><filterColumn colId="1"><customFilters><customFilter operator="greaterThan" val="3"/></customFilters></filterColumn><filterColumn colId="2"><top10 val="3"/></filterColumn></autoFilter></worksheet>"##;
        let f = parse(x).unwrap();
        assert_eq!(f.range, (2, 1, 5, 2));
        assert!(matches!(&f.cols[0], FilterCol::Values { col: 0, values } if values.contains("a")));
        assert!(matches!(&f.cols[1], FilterCol::Custom { col: 1, op: Cmp::Gt, .. }));
        assert!(matches!(&f.cols[2], FilterCol::Raw(_)));
        let out = to_xml(&f).unwrap();
        assert!(out.contains(r##"<autoFilter ref="A2:B5">"##) && out.contains("<top10 val=\"3\"/>"), "{out}");
        let f2 = parse(&format!("<worksheet>{out}</worksheet>")).unwrap();
        assert_eq!(f.cols.len(), f2.cols.len());
    }

    #[test]
    fn filter_round_trip_and_apply() {
        let mut w = Workbook::new("f");
        w.fill(0, &[vec!["城市".into(), "销量".into()], vec!["北京".into(), "3".into()], vec!["上海".into(), "5".into()], vec!["北京".into(), "7".into()]]).unwrap();
        w.model.set_selected_cell(2, 1).unwrap();
        assert!(w.toggle_filter().unwrap());
        w.filter_values(1, Some(HashSet::from(["北京".to_string()]))).unwrap();
        assert!(w.model.get_model().is_row_hidden(0, 3).unwrap());
        assert!(!w.model.get_model().is_row_hidden(0, 2).unwrap() && !w.model.get_model().is_row_hidden(0, 4).unwrap());
        let bytes = w.save(FileKind::Xlsx).unwrap();
        let xml = {
            let pkg = Package::read(&bytes).unwrap();
            let main = pkg.main_part().unwrap();
            let (_, part) = crate::preserve::sheet_parts(&pkg, &main)[0].clone();
            pkg.text(&part).unwrap()
        };
        assert!(xml.contains(r##"<autoFilter ref="A1:B4">"##), "{xml}");
        assert!(xml.contains(r##"hidden="1""##), "{xml}");
        let w2 = Workbook::open(&bytes, FileKind::Xlsx, "f").unwrap();
        let f = w2.auto_filter(0).unwrap();
        assert!(f.filters_column(1));
        assert!(w2.model.get_model().is_row_hidden(0, 3).unwrap());
        let mut w3 = w2;
        w3.model.set_selected_cell(2, 1).unwrap();
        assert!(!w3.toggle_filter().unwrap());
        assert!(!w3.model.get_model().is_row_hidden(0, 3).unwrap());
        let pkg = Package::read(&w3.save(FileKind::Xlsx).unwrap()).unwrap();
        let main = pkg.main_part().unwrap();
        let (_, part) = crate::preserve::sheet_parts(&pkg, &main)[0].clone();
        assert!(!pkg.text(&part).unwrap().contains("<autoFilter"));
    }

    #[test]
    fn custom_filter_hides() {
        let mut w = Workbook::new("g");
        w.fill(0, &[vec!["名称".into(), "数量".into()], vec!["a".into(), "3".into()], vec!["b".into(), "9".into()]]).unwrap();
        w.model.set_selected_cell(1, 1).unwrap();
        w.toggle_filter().unwrap();
        w.filter_custom(2, Some((Cmp::Gt, "4".into()))).unwrap();
        assert!(w.model.get_model().is_row_hidden(0, 2).unwrap() && !w.model.get_model().is_row_hidden(0, 3).unwrap());
    }
}
