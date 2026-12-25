//! Worksheet-level `<autoFilter>`: IronCalc does not model it, so the
//! workbook keeps a per-sheet copy, injects it into the saved sheet XML
//! (see [`crate::preserve`]) and applies the hidden-row flags itself.

use pureoffice_opc::{Package, esc};
use quick_xml::Reader;
use quick_xml::events::Event;
use std::collections::{BTreeSet, HashSet};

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
#[derive(Clone, Debug, PartialEq)]
pub enum FilterCol {
    /// `<filters>`: shown values as formatted text; `""` is the blank row.
    Values { col: u32, values: HashSet<String> },
    /// `<customFilters>` with a single comparison.
    Custom { col: u32, op: Cmp, val: String },
    /// `<top10>`: keep the `val` highest (`top=1`) or lowest rows;
    /// `percent` takes a share of the count instead of a fixed number.
    Top10 { col: u32, val: f64, top: bool, percent: bool },
    /// `<dynamicFilter>`: the subset we evaluate — averages and the common
    /// date windows (today/yesterday/tomorrow, this|last|next week|month|
    /// year, yearToDate). Anything else stays `Raw`.
    Dynamic { col: u32, kind: String },
    /// `<colorFilter>`: `by_fill` compares the cell fill (cellColor="1"),
    /// else the font color; `rgb` like "#FF0000".
    Color { col: u32, dxf_id: u32, by_fill: bool, rgb: Option<String> },
    /// Anything we don't evaluate (date groups, custom icons …): kept
    /// verbatim so saving loses nothing. Rows stay shown.
    Raw(String),
}

#[derive(Clone, Debug, Default, PartialEq)]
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
        matches!(self.on(col), Some(FilterCol::Values { .. } | FilterCol::Custom { .. } | FilterCol::Top10 { .. } | FilterCol::Dynamic { .. } | FilterCol::Color { .. }))
    }
}

impl FilterCol {
    pub fn col(&self) -> u32 {
        match self {
            FilterCol::Values { col, .. } | FilterCol::Custom { col, .. } | FilterCol::Top10 { col, .. } | FilterCol::Dynamic { col, .. } | FilterCol::Color { col, .. } => *col,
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
        // The typed single children we understand; each emits its own kind.
        let get = |n: &str| inner.iter().find(|(name, ..)| name.as_str() == n);
        if let (Some(c), Some((_, ta, _))) = (col, get("top10")) && inner.len() == 1 {
            let num = |k: &str, d: &'static str| -> String { ta.iter().find(|(key, _)| key.as_str() == k).map(|(_, v)| v.clone()).unwrap_or_else(|| d.to_string()) };
            f.cols.push(FilterCol::Top10 { col: c, val: num("val", "10").parse().unwrap_or(10.), top: num("top", "1") != "0", percent: num("percent", "0") == "1" });
            continue;
        }
        if let (Some(c), Some((_, da, _))) = (col, get("dynamicFilter")) && inner.len() == 1 {
            let kind = da.iter().find(|(k, _)| k.as_str() == "type").map(|(_, v)| v.clone()).unwrap_or_default();
            const DYN: &[&str] = &["aboveAverage", "belowAverage", "today", "yesterday", "tomorrow", "thisWeek", "lastWeek", "nextWeek", "thisMonth", "lastMonth", "nextMonth", "thisQuarter", "lastQuarter", "nextQuarter", "thisYear", "lastYear", "nextYear", "yearToDate"];
            if DYN.contains(&kind.as_str()) {
                f.cols.push(FilterCol::Dynamic { col: c, kind });
            } else {
                f.cols.push(FilterCol::Raw(frag));
            }
            continue;
        }
        if let (Some(c), Some((_, ca, _))) = (col, get("colorFilter")) && inner.len() == 1 {
            let dxf_id = ca.iter().find(|(k, _)| k.as_str() == "dxfId").and_then(|(_, v)| v.parse().ok()).unwrap_or(u32::MAX);
            let by_fill = ca.iter().find(|(k, _)| k.as_str() == "cellColor").map(|(_, v)| v.as_str()).unwrap_or("1") == "1";
            f.cols.push(FilterCol::Color { col: c, dxf_id, by_fill, rgb: None });
            continue;
        }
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
            FilterCol::Top10 { col, val, top, percent } => {
                let v = if val.fract() == 0.0 { format!("{val:.0}") } else { format!("{val}") };
                s.push_str(&format!(r#"<filterColumn colId="{col}"><top10 top="{}" percent="{}" val="{v}"/></filterColumn>"#, *top as u8, *percent as u8));
            }
            FilterCol::Dynamic { col, kind } => {
                s.push_str(&format!(r#"<filterColumn colId="{col}"><dynamicFilter type="{kind}"/></filterColumn>"#));
            }
            FilterCol::Color { col, dxf_id, by_fill, .. } => {
                let d = if *dxf_id == u32::MAX { 0 } else { *dxf_id };
                s.push_str(&format!(r#"<filterColumn colId="{col}"><colorFilter dxfId="{d}" cellColor="{}"/></filterColumn>"#, *by_fill as u8));
            }
            FilterCol::Raw(frag) => s.push_str(frag),
        }
    }
    s.push_str("</autoFilter>");
    Some(s)
}

/// Does a cell showing `shown` (formatted) with raw content `raw` pass `f`?
/// `nums` is the column's numeric values (Top10 and averages need them);
/// `today` is the current day as an Excel serial (dynamic date windows).
fn passes(f: &FilterCol, shown: &str, raw: &str, nums: &[f64], today: i32) -> bool {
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
        FilterCol::Top10 { val, top, percent, .. } => {
            let Ok(v) = raw.parse::<f64>() else { return false };
            let mut s = nums.to_vec();
            s.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
            if *percent {
                let n = (nums.len() as f64 * val / 100.).ceil().max(1.) as usize;
                if *top { v >= s[s.len().saturating_sub(n)] } else { v <= s[n.min(s.len()) - 1] }
            } else {
                let n = *val as usize;
                if *top { s.iter().rev().take(n.max(1)).any(|&x| v == x) } else { s.iter().take(n.max(1)).any(|&x| v == x) }
            }
        }
        FilterCol::Dynamic { kind, .. } => {
            let Ok(v) = raw.parse::<f64>() else { return false };
            match kind.as_str() {
                "aboveAverage" => !nums.is_empty() && v > nums.iter().sum::<f64>() / nums.len() as f64,
                "belowAverage" => !nums.is_empty() && v < nums.iter().sum::<f64>() / nums.len() as f64,
                _ => {
                    // Date window in Excel serials (1900 system).
                    let d = v.floor() as i32;
                    let (lo, hi) = date_window(kind, today);
                    lo <= d && d <= hi
                }
            }
        }
        FilterCol::Color { .. } => true, // needs the cell style; apply_filter checks it
        FilterCol::Raw(_) => true,
    }
}

/// (first, last) Excel serial day of a `<dynamicFilter>` date window around
/// `today` (day 1 = 1900-01-01). Unknown kinds pass nothing.
fn date_window(kind: &str, today: i32) -> (i32, i32) {
    // civil_from_days on z = serial - 25569 (serial of 1970-01-01).
    let (y, m, wd) = {
        let z = (today - 25569) as i64;
        let z = z + 719468;
        let era = z.div_euclid(146097);
        let doe = z.rem_euclid(146097);
        let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
        let y = yoe + era * 400;
        let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
        let mp = (5 * doy + 2) / 153;
        let m = if mp < 10 { mp + 3 } else { mp - 9 };
        let wd = ((today - 25569) as i64 + 4).rem_euclid(7) as i32; // 1970-01-01 = Thursday(4), 0=Sun
        (if m <= 2 { y + 1 } else { y } as i32, m as i32, wd)
    };
    let days_from = |mut y: i32, m: i32, d: i32| -> i32 {
        // days_from_civil + the 1900 offset.
        y -= (m <= 2) as i32;
        let era = y.div_euclid(400);
        let yoe = y - era * 400;
        let mp = if m > 2 { m - 3 } else { m + 9 };
        let doy = (153 * mp + 2) / 5 + d - 1;
        let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
        era * 146097 + doe - 719468 + 25569
    };
    let month_start = days_from(y, m, 1);
    let dim = |y: i32, m: i32| days_from(if m == 12 { y + 1 } else { y }, if m == 12 { 1 } else { m + 1 }, 1) - days_from(y, m, 1);
    let quarter_start = |y: i32, q_off: i32| {
        let q0 = (m - 1) / 3 * 3 + 1 + q_off * 3;
        days_from(y + (q0 - 1) / 12, (q0 - 1) % 12 + 1, 1)
    };
    let match_wd = wd; // 0=Sunday .. 6=Saturday
    let week_start = today - (match_wd + 6) % 7; // Monday of this week
    match kind {
        "today" => (today, today),
        "yesterday" => (today - 1, today - 1),
        "tomorrow" => (today + 1, today + 1),
        "thisWeek" => (week_start, week_start + 6),
        "lastWeek" => (week_start - 7, week_start - 1),
        "nextWeek" => (week_start + 7, week_start + 13),
        "thisMonth" => (month_start, month_start + dim(y, m) - 1),
        "lastMonth" => {
            let (py, pm) = if m == 1 { (y - 1, 12) } else { (y, m - 1) };
            (days_from(py, pm, 1), month_start - 1)
        }
        "nextMonth" => {
            let (ny, nm) = if m == 12 { (y + 1, 1) } else { (y, m + 1) };
            (month_start + dim(y, m), month_start + dim(y, m) + dim(ny, nm) - 1)
        }
        "thisQuarter" => (quarter_start(y, 0), quarter_start(y, 1) - 1),
        "lastQuarter" => (quarter_start(y, -1), quarter_start(y, 0) - 1),
        "nextQuarter" => (quarter_start(y, 1), quarter_start(y, 2) - 1),
        "thisYear" => (days_from(y, 1, 1), days_from(y, 12, 31)),
        "lastYear" => (days_from(y - 1, 1, 1), days_from(y - 1, 12, 31)),
        "nextYear" => (days_from(y + 1, 1, 1), days_from(y + 1, 12, 31)),
        "yearToDate" => (days_from(y, 1, 1), today),
        _ => (0, -1),
    }
}

/// `today` as an Excel serial (1900 date system, no leap-bug compensation).
pub fn today_serial() -> i32 {
    let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    (secs / 86400) as i32 + 25569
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

    /// The filter the dropdown commands act on: the open table's
    /// ([`filter_table`](Self::filter_table)), else the sheet's.
    pub fn active_filter(&self, sheet: u32) -> Option<&AutoFilter> { self.filter_for(self.sheet_name(sheet).as_ref()?) }
    fn filter_for(&self, name: &str) -> Option<&AutoFilter> {
        if let Some(t) = &self.filter_table && let Some(f) = self.x.tables.iter().find(|x| x.sheet == name && x.name == *t).and_then(|x| x.filter.as_ref()) { return Some(f) }
        self.filters.get(name)
    }
    fn filter_mut(&mut self, name: &str) -> Option<&mut AutoFilter> {
        if let Some(t) = self.filter_table.clone() && let Some(i) = self.x.tables.iter().position(|x| x.sheet == name && x.name == t && x.filter.is_some()) { return self.x.tables[i].filter.as_mut() }
        self.filters.get_mut(name)
    }

    /// Toggle 筛选: inside an existing filter removes it and unhides the
    /// rows; otherwise the selected cells get one (top row = header), or with
    /// one cell selected its region. Errors when that is a single row.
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
            // All but what a folded group or another filter hides.
            let (ur, _) = self.used(sheet);
            self.refresh_hidden(sheet, true, 1, ur)?;
            return Ok(false);
        }
        let (r1, c1, r2, c2) = self.filter_area(sheet, (r, c));
        if r2 <= r1 {
            return Err("no table at the selection".into());
        }
        self.filters.insert(name, AutoFilter { range: (r1, c1, r2, c2), cols: vec![] });
        Ok(true)
    }

    /// What 筛选 covers: several selected cells as they are (whole columns and
    /// rows as far as they are used, a row of titles down to the end of its
    /// data), otherwise the region around the cell.
    fn filter_area(&self, sheet: u32, (r, c): (i32, i32)) -> (i32, i32, i32, i32) {
        let (r1, c1, r2, c2) = self.selection();
        let one = (r1, c1) == (r2, c2) || self.model.get_merged_cells(sheet).unwrap_or_default().iter().any(|m| (m.row, m.column, m.last_row(), m.last_column()) == (r1, c1, r2, c2));
        let region = self.region(sheet, r, c);
        if one { return region }
        let (ur, uc) = self.used(sheet);
        let r2 = if r1 == r2 { region.2 } else { r2 };
        (r1, c1, r2.min(ur), c2.min(uc.max(c1)))
    }

    /// Replace (or clear, with `None`) the value filter on column `col`,
    /// then hide the data rows that fail.
    pub fn filter_values(&mut self, col: i32, values: Option<HashSet<String>>) -> Result<(), String> {
        let sheet = self.model.get_selected_sheet();
        let Some(name) = self.sheet_name(sheet).as_ref().cloned() else { return Ok(()) };
        let Some(f) = self.filter_mut(&name) else { return Ok(()) };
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
        let Some(f) = self.filter_mut(&name) else { return Ok(()) };
        let id = (col - f.range.1).max(0) as u32;
        f.cols.retain(|x| x.col() != id);
        if let Some((op, val)) = cond {
            f.cols.push(FilterCol::Custom { col: id, op, val });
        }
        self.apply_filter(sheet)
    }

    /// A `<top10>` filter on `col`: the `val` highest (`top`) or lowest
    /// rows; `percent` takes that share of the count. `None` clears.
    pub fn filter_top10(&mut self, col: i32, cond: Option<(f64, bool, bool)>) -> Result<(), String> {
        let sheet = self.model.get_selected_sheet();
        let Some(name) = self.sheet_name(sheet).as_ref().cloned() else { return Ok(()) };
        let Some(f) = self.filter_mut(&name) else { return Ok(()) };
        let id = (col - f.range.1).max(0) as u32;
        f.cols.retain(|x| x.col() != id);
        if let Some((val, top, percent)) = cond {
            f.cols.push(FilterCol::Top10 { col: id, val, top, percent });
        }
        self.apply_filter(sheet)
    }

    /// A `<dynamicFilter>` on `col` ("aboveAverage", "today", "thisMonth"
    /// … the kinds we evaluate); `None` clears.
    pub fn filter_dynamic(&mut self, col: i32, kind: Option<&str>) -> Result<(), String> {
        let sheet = self.model.get_selected_sheet();
        let Some(name) = self.sheet_name(sheet).as_ref().cloned() else { return Ok(()) };
        let Some(f) = self.filter_mut(&name) else { return Ok(()) };
        let id = (col - f.range.1).max(0) as u32;
        f.cols.retain(|x| x.col() != id);
        if let Some(k) = kind {
            f.cols.push(FilterCol::Dynamic { col: id, kind: k.to_string() });
        }
        self.apply_filter(sheet)
    }

    /// A `<colorFilter>` on `col` matching the cell fill (`by_fill`) or
    /// font color `rgb` (#RRGGBB); `None` clears. We remember `rgb` for the
    /// in-session check and record a dxf so the file round-trips.
    pub fn filter_color(&mut self, col: i32, cond: Option<(bool, String)>) -> Result<(), String> {
        let sheet = self.model.get_selected_sheet();
        let Some(name) = self.sheet_name(sheet).as_ref().cloned() else { return Ok(()) };
        let dxf_id = if let Some((by_fill, rgb)) = &cond {
            // Only CF rules allocate dxfs, so park a never-true formula rule
            // on XFD1048576 long enough to register ours, then remove it.
            let dxf = crate::calc::types::Dxf {
                fill: by_fill.then(|| crate::calc::types::Fill { color: crate::calc::types::Color::Rgb(rgb.clone()) }),
                font: (!*by_fill).then(|| crate::calc::types::DxfFont { color: crate::calc::types::Color::Rgb(rgb.clone()), ..Default::default() }),
                ..Default::default()
            };
            let before = self.cf_list(sheet).into_iter().map(|v| v.index).max().map(|i| i + 1).unwrap_or(0);
            self.model.add_conditional_formatting(sheet, "XFD1048576", crate::calc::cf_types::CfRuleInput::Formula { formula: "FALSE".to_string(), format: dxf, stop_if_true: false }).map_err(|e| e.to_string())?;
            let view = self.cf_list(sheet).into_iter().find(|v| v.index == before);
            let id = match view.map(|v| v.cf_rule) {
                Some(crate::calc::cf_types::CfRule::Formula { dxf_id, .. }) => dxf_id,
                _ => u32::MAX,
            };
            let _ = self.model.delete_conditional_formatting(sheet, before as u32);
            id
        } else {
            u32::MAX
        };
        let Some(f) = self.filter_mut(&name) else { return Ok(()) };
        let id_col = (col - f.range.1).max(0) as u32;
        f.cols.retain(|x| x.col() != id_col);
        if let Some((by_fill, rgb)) = cond {
            f.cols.push(FilterCol::Color { col: id_col, dxf_id, by_fill, rgb: Some(rgb) });
        }
        self.apply_filter(sheet)
    }

    /// Re-hide the rows of `sheet`'s filter ranges; those in a folded group
    /// stay hidden whether they pass or not.
    pub(crate) fn apply_filter(&mut self, sheet: u32) -> Result<(), String> {
        let name = self.sheet_name(sheet);
        let Some(name) = name.as_ref() else { return Ok(()) };
        let Some(f) = self.filter_for(name).cloned() else { return Ok(()) };
        let out = self.filter_excluded(sheet);
        let folded = self.outline(sheet).folds(true);
        for r in f.range.0 + 1..=f.range.2 { self.set_hidden(sheet, true, r, r, out.contains(&r) || folded.iter().any(|g| g.contains(r)))?; }
        Ok(())
    }

    /// The sheet's filter follows `n` rows (`rows`) or columns put in at
    /// `at` or taken out (`n` < 0), and goes with its header row.
    pub(crate) fn filter_shift(&mut self, sheet: u32, rows: bool, at: i32, n: i32) {
        let Some(name) = self.sheet_name(sheet) else { return };
        let Some(f) = self.filters.get_mut(&name) else { return };
        let (a, b) = if rows { (f.range.0, f.range.2) } else { (f.range.1, f.range.3) };
        // The last one taken out.
        let last = at - n - 1;
        let (na, nb) = if n > 0 { (if at <= a { a + n } else { a }, if at <= b { b + n } else { b }) } else {
            if at <= a && (b <= last || rows && a <= last) {
                let filtered = !f.cols.is_empty();
                self.filters.remove(&name);
                // What it hid shows again.
                if rows && filtered { let _ = self.refresh_hidden(sheet, true, at, b + n); }
                return;
            }
            (if a > last { a + n } else { a.min(at) }, if b > last { b + n } else { b.min(at - 1) })
        };
        if rows { (f.range.0, f.range.2) = (na, nb); return }
        (f.range.1, f.range.3) = (na, nb);
        if n > 0 { if at > a && at <= b { crate::tables::shift_filter_cols(f, (at - a) as u32, n); } }
        else if at.max(a) <= last.min(b) { crate::tables::shift_filter_cols(f, (at.max(a) - a) as u32, at.max(a) - last.min(b) - 1); }
    }

    /// Rows `a..=b` hold other records now: hide the ones the filters leave
    /// out and show those `before` left out that they no longer do.
    pub(crate) fn refilter(&mut self, sheet: u32, (a, b): (i32, i32), before: &BTreeSet<i32>) -> Result<(), String> {
        let out = self.filter_excluded(sheet);
        let folded = self.outline(sheet).folds(true);
        for r in a..=b {
            let hidden = self.is_hidden(sheet, true, r);
            let hide = out.contains(&r) || hidden && (!before.contains(&r) || folded.iter().any(|g| g.contains(r)));
            if hide != hidden { self.set_hidden(sheet, true, r, r, hide)?; }
        }
        Ok(())
    }

    /// Every row a filter on `sheet` leaves out: its own, its tables' and
    /// an in-place 高级筛选's.
    pub(crate) fn filter_excluded(&self, sheet: u32) -> BTreeSet<i32> {
        let Some(name) = self.sheet_name(sheet) else { return BTreeSet::new() };
        let mut out = self.x.sheets.get(&name).and_then(|s| s.adv_filter.as_ref()).map(|f| f.out.clone()).unwrap_or_default();
        let tables = self.x.tables.iter().filter(|t| t.sheet == name).filter_map(|t| t.filter.as_ref());
        for f in self.filters.get(&name).into_iter().chain(tables).filter(|f| !f.cols.is_empty()) { out.extend(self.filtered_out(sheet, f)); }
        out
    }

    /// The data rows that fail one of `f`'s conditions.
    fn filtered_out(&self, sheet: u32, f: &AutoFilter) -> BTreeSet<i32> {
        let (r1, c1, r2, _) = f.range;
        let today = today_serial();
        // Context each rule needs once: the column's numbers and, for color
        // filters, the dxf's rgb (or the rgb we stored when adding it).
        let ctx: Vec<(Vec<f64>, Option<String>)> = f.cols.iter().map(|fc| {
            let c = c1 + fc.col() as i32;
            let nums = (r1 + 1..=r2).filter_map(|r| self.model.get_cell_content(sheet, r, c).ok()?.parse::<f64>().ok()).collect();
            let rgb = match fc {
                FilterCol::Color { dxf_id, by_fill, rgb, .. } => rgb.clone().or_else(|| {
                    let dxf = self.model.get_model().workbook.styles.dxfs.get(*dxf_id as usize)?;
                    let col = if *by_fill { &dxf.fill.as_ref()?.color } else { &dxf.font.as_ref()?.color };
                    (col != &crate::calc::types::Color::None).then(|| self.model.resolve_color(col))
                }),
                _ => None,
            };
            (nums, rgb)
        }).collect();
        (r1 + 1..=r2).filter(|&r| {
            !f.cols.iter().zip(&ctx).all(|(fc, (nums, frgb))| {
                let c = c1 + fc.col() as i32;
                if let FilterCol::Color { by_fill, .. } = fc {
                    let Some(want) = frgb else { return true };
                    let Ok(st) = self.model.get_cell_style(sheet, r, c) else { return true };
                    let col = if *by_fill { &st.fill.color } else { &st.font.color };
                    return self.model.resolve_color(col).eq_ignore_ascii_case(want);
                }
                let shown = self.model.get_formatted_cell_value(sheet, r, c).unwrap_or_default();
                let raw = self.model.get_cell_content(sheet, r, c).unwrap_or_default();
                passes(fc, &shown, &raw, nums, today)
            })
        }).collect()
    }

    /// The distinct formatted values of a filter column's data rows,
    /// text-sorted with blanks ("") last.
    pub fn filter_column_values(&self, col: i32) -> Vec<String> {
        let sheet = self.model.get_selected_sheet();
        let Some(f) = self.active_filter(sheet) else { return vec![] };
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

    /// Distinct (fill, font) colors across the filter column's data rows,
    /// resolved to "#RRGGBB" — the swatches a color filter can pick.
    pub fn filter_column_colors(&self, col: i32) -> (Vec<String>, Vec<String>) {
        let sheet = self.model.get_selected_sheet();
        let Some(f) = self.active_filter(sheet) else { return (vec![], vec![]) };
        let (mut fills, mut fonts) = (vec![], vec![]);
        for r in f.range.0 + 1..=f.range.2 {
            if let Ok(st) = self.model.get_cell_style(sheet, r, col) {
                for (list, c) in [(&mut fills, &st.fill.color), (&mut fonts, &st.font.color)] {
                    if *c != crate::calc::types::Color::None {
                        let rgb = self.model.resolve_color(c);
                        if !list.contains(&rgb) {
                            list.push(rgb);
                        }
                    }
                }
            }
        }
        (fills, fonts)
    }

    /// Sort the sheet's filter range by `col`, keeping the header on top.
    /// Hidden (filtered-out) rows stay where they are, like Excel.
    pub fn sort_filter_col(&mut self, col: i32, desc: bool) -> Result<(), String> {
        let sheet = self.model.get_selected_sheet();
        let Some(name) = self.sheet_name(sheet).as_ref().cloned() else { return Err("no filter".into()) };
        let Some(f) = self.filter_for(&name).cloned() else { return Err("no filter".into()) };
        let (r1, c1, r2, c2) = f.range;
        self.sort_by_keys(sheet, (r1, c1, r2, c2), &[crate::SortKey { column: col, desc }], true)?;
        self.apply_filter(sheet)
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
        assert!(matches!(&f.cols[2], FilterCol::Top10 { col: 2, val, top: true, percent: false } if *val == 3.));
        let out = to_xml(&f).unwrap();
        assert!(out.contains(r##"<autoFilter ref="A2:B5">"##) && out.contains(r##"<top10 top="1" percent="0" val="3"/>"##), "{out}");
        let f2 = parse(&format!("<worksheet>{out}</worksheet>")).unwrap();
        assert_eq!(f.cols.len(), f2.cols.len());
    }

    #[test]
    fn a_filter_covers_the_selected_cells_and_no_more() {
        let mut w = Workbook::new("f");
        for r in 1..=5 { for c in 1..=3 { w.model.set_user_input(0, r, c, &format!("{r}{c}")).unwrap(); } }
        for c in 4..=7 { w.model.set_user_input(0, 1, c, "=1+1").unwrap(); }
        w.model.set_user_input(0, 6, 4, "x").unwrap();
        for (from, to, want) in [((1, 1), (5, 3), (1, 1, 5, 3)), ((1, 1), (1, 3), (1, 1, 6, 3)), ((1, 2), (1_048_576, 3), (1, 2, 6, 3)), ((2, 2), (2, 2), (1, 1, 6, 7))] {
            w.select(from, to);
            assert!(w.toggle_filter().unwrap());
            assert_eq!(w.auto_filter(0).unwrap().range, want);
            let xml = { let pkg = Package::read(&w.save(FileKind::Xlsx).unwrap()).unwrap(); let (_, part) = crate::preserve::sheet_parts(&pkg, &pkg.main_part().unwrap())[0].clone(); pkg.text(&part).unwrap() };
            assert!(xml.contains(&format!("<autoFilter ref=\"{}{}:{}{}\"", crate::column_name(want.1), want.0, crate::column_name(want.3), want.2)), "{xml}");
            assert!(!w.toggle_filter().unwrap());
        }
    }

    /// Filtering hides rows and leaves the selection alone; the active cell
    /// steps off a row that goes.
    #[test]
    fn filtering_keeps_the_selection() {
        let regions = || {
            let mut w = Workbook::new("f");
            let row = |a: &str, b: &str, c: &str| vec![a.to_string(), b.into(), c.into()];
            w.fill(0, &[row("Region", "Item", "Sales"), row("North", "a", "1"), row("South", "b", "2"), row("East", "c", "3"), row("North", "d", "4"), row("South", "e", "5")]).unwrap();
            w.select((1, 1), (6, 3));
            assert!(w.toggle_filter().unwrap());
            w
        };
        let active = |w: &Workbook| { let v = w.model.get_selected_view(); (v.row, v.column) };
        let keep = || Some(HashSet::from(["North".to_string(), "East".to_string()]));
        for (anchor, cursor, cell) in [((1, 1), (6, 3), (1, 1)), ((6, 3), (1, 1), (5, 3)), ((3, 2), (6, 3), (4, 2)), ((2, 1), (2, 3), (2, 1))] {
            let mut w = regions();
            w.select(anchor, cursor);
            let was = w.selection();
            w.filter_values(1, keep()).unwrap();
            assert_eq!((1..=6).filter(|&r| w.is_hidden(0, true, r)).collect::<Vec<_>>(), [3, 6]);
            assert_eq!((w.selection(), active(&w)), (was, cell), "{anchor:?}");
            // The status bar adds up the rows that show.
            if was == (1, 1, 6, 3) { let s = w.stats(); assert_eq!((s.count, s.numbers, s.sum), (12, 3, 8.)); }
            w.filter_values(1, None).unwrap();
            assert_eq!((w.selection(), active(&w)), (was, cell), "{anchor:?}");
        }
        // All of it hidden: one cell, on the next row that shows.
        let mut w = regions();
        w.select((3, 2), (3, 2));
        w.filter_values(1, keep()).unwrap();
        assert_eq!(w.selection(), (4, 2, 4, 2));
        // 按所选单元格值筛选, from inside a selection.
        let mut w = regions();
        w.select((2, 1), (6, 3));
        assert_eq!(w.filter_by_active().unwrap(), 3);
        assert_eq!((w.selection(), active(&w)), ((2, 1, 6, 3), (2, 1)));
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
    fn the_filter_follows_inserted_and_deleted_rows_and_columns() {
        let mut w = Workbook::new("f");
        w.fill(0, &["城市,销量,备注", "北京,3,x", "上海,5,y", "北京,7,z"].map(|r| r.split(',').map(String::from).collect())).unwrap();
        w.model.set_selected_cell(1, 1).unwrap();
        w.toggle_filter().unwrap();
        w.filter_values(1, Some(HashSet::from(["北京".to_string()]))).unwrap();
        w.filter_custom(2, Some((Cmp::Gt, "4".into()))).unwrap();
        let hidden = |w: &Workbook| (1..=9).filter(|&r| w.model.get_model().is_row_hidden(0, r).unwrap()).collect::<Vec<_>>();
        let state = |w: &Workbook| { let f = w.auto_filter(0).unwrap(); (f.range, f.cols.iter().map(FilterCol::col).collect::<Vec<_>>()) };
        assert_eq!((hidden(&w), state(&w)), (vec![2, 3], ((1, 1, 4, 3), vec![0, 1])));
        let columns = |w: &mut Workbook, at: i32, n: i32| {
            if n > 0 { w.model.insert_columns(0, at, n).unwrap() } else { w.model.delete_columns(0, at, -n).unwrap() }
            w.x_adjust(0, false, at, n.abs(), n > 0);
        };
        // Above and inside; left of it and inside.
        w.insert_rows_at(0, 1, 2).unwrap();
        w.insert_rows_at(0, 5, 1).unwrap();
        assert_eq!((hidden(&w), state(&w)), (vec![4, 6], ((3, 1, 7, 3), vec![0, 1])));
        columns(&mut w, 1, 1);
        columns(&mut w, 3, 1);
        assert_eq!(state(&w), ((3, 2, 7, 5), vec![0, 2]));
        assert_eq!(w.filter_excluded(0), [4, 5, 6].into());
        // A group over it opens with the filtered rows still hidden.
        w.group(0, true, 4, 7).unwrap();
        w.show_outline_level(0, true, 1).unwrap();
        w.show_outline_level(0, true, 2).unwrap();
        assert_eq!(hidden(&w), [4, 5, 6]);
        w.clear_outline(0).unwrap();
        let back = Workbook::open(&w.save(FileKind::Xlsx).unwrap(), FileKind::Xlsx, "f").unwrap();
        assert_eq!(state(&back), state(&w));
        // Out again: the last row, a column to its left, a filtered one.
        w.delete_rows_at(0, 7, 2).unwrap();
        columns(&mut w, 1, -1);
        columns(&mut w, 1, -1);
        assert_eq!(state(&w), ((3, 1, 6, 3), vec![1]));
        // The header row takes the filter along, and its rows show.
        w.delete_rows_at(0, 2, 2).unwrap();
        assert!(w.auto_filter(0).is_none() && hidden(&w).is_empty());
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

    #[test]
    fn top10_dynamic_color_filters() {
        let mut w = Workbook::new("g");
        w.fill(0, &[vec!["名称".into(), "数量".into()], vec!["a".into(), "3".into()], vec!["b".into(), "9".into()], vec!["c".into(), "6".into()], vec!["d".into(), "1".into()]]).unwrap();
        w.model.set_selected_cell(1, 1).unwrap();
        w.toggle_filter().unwrap();
        // Top 2 keeps 9 and 6 (rows 3,4); 3 and 1 hide.
        w.filter_top10(2, Some((2., true, false))).unwrap();
        assert!(!w.model.get_model().is_row_hidden(0, 3).unwrap() && !w.model.get_model().is_row_hidden(0, 4).unwrap());
        assert!(w.model.get_model().is_row_hidden(0, 2).unwrap() && w.model.get_model().is_row_hidden(0, 5).unwrap());
        // Bottom 25% = 1 row (the 1).
        w.filter_top10(2, Some((25., false, true))).unwrap();
        assert!(!w.model.get_model().is_row_hidden(0, 5).unwrap() && w.model.get_model().is_row_hidden(0, 3).unwrap());
        // aboveAverage: mean = 19/4 = 4.75 → 9 and 6 show.
        w.filter_dynamic(2, Some("aboveAverage")).unwrap();
        assert!(!w.model.get_model().is_row_hidden(0, 3).unwrap() && !w.model.get_model().is_row_hidden(0, 4).unwrap());
        assert!(w.model.get_model().is_row_hidden(0, 2).unwrap() && w.model.get_model().is_row_hidden(0, 5).unwrap());
        // today: a serial of today shows, today-10 hides.
        let today = today_serial();
        w.model.set_user_input(0, 2, 2, &today.to_string()).unwrap();
        w.model.set_user_input(0, 3, 2, &(today - 10).to_string()).unwrap();
        w.filter_dynamic(2, Some("today")).unwrap();
        assert!(!w.model.get_model().is_row_hidden(0, 2).unwrap() && w.model.get_model().is_row_hidden(0, 3).unwrap());
        // Color: paint row 4's fill red, filter to it.
        w.model.update_range_style(&crate::calc::expressions::types::Area { sheet: 0, row: 4, column: 2, width: 1, height: 1 }, "fill.color", "#FF0000").unwrap();
        let (fills, _) = w.filter_column_colors(2);
        assert!(fills.iter().any(|c| c.eq_ignore_ascii_case("#FF0000")), "{fills:?}");
        w.filter_color(2, Some((true, "#FF0000".into()))).unwrap();
        assert!(!w.model.get_model().is_row_hidden(0, 4).unwrap() && w.model.get_model().is_row_hidden(0, 3).unwrap());
        // All three kinds survive the xlsx round-trip. The date step left
        // big serials in B2/B3, so top-2 keeps rows 2 and 3, hides 4 and 5.
        w.filter_top10(2, Some((2., true, false))).unwrap();
        let bytes = w.save(FileKind::Xlsx).unwrap();
        let w2 = Workbook::open(&bytes, FileKind::Xlsx, "g").unwrap();
        let f = w2.auto_filter(0).unwrap();
        assert!(matches!(f.on(2), Some(FilterCol::Top10 { val, .. }) if *val == 2.), "{:?}", f.on(2));
        assert!(w2.model.get_model().is_row_hidden(0, 4).unwrap() && w2.model.get_model().is_row_hidden(0, 5).unwrap() && !w2.model.get_model().is_row_hidden(0, 2).unwrap());
    }
}
