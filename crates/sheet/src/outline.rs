//! 分组 and 分类汇总: outline levels on rows and columns (`<row
//! outlineLevel collapsed>`, `<col …>`, `sheetFormatPr` outlineLevelRow /
//! outlineLevelCol, `sheetPr/outlinePr`), folding a group, showing a level,
//! and SUBTOTAL rows that build their own groups. IronCalc keeps only the
//! rows' and columns' hidden flags; the levels live on [`SheetExt`].

use crate::{Workbook, column_name, ext::SheetExt, printing::Rect};
use pureoffice_opc::{Package, xml::{parse, without_attr}};
use std::collections::{BTreeMap, BTreeSet};

/// Excel's deepest outline level.
pub const MAX_LEVEL: u8 = 7;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Outline {
    /// outlineLevel of grouped rows / columns (absent = 0).
    pub rows: BTreeMap<i32, u8>,
    pub cols: BTreeMap<i32, u8>,
    /// Folded groups by (summary row / column, level): nested groups ending
    /// together share a summary, and the file's `collapsed="1"` with it. A
    /// flag read on a row no group has is kept at level 0.
    pub rows_collapsed: BTreeSet<(i32, u8)>,
    pub cols_collapsed: BTreeSet<(i32, u8)>,
    /// `outlinePr summaryBelow="0"` / `summaryRight="0"`: summaries sit above / to the left.
    pub above: bool,
    pub left: bool,
}

/// One group: a run of rows (columns) at `level` or deeper.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Group { pub level: u8, pub start: i32, pub end: i32 }

impl Group { pub fn contains(&self, i: i32) -> bool { (self.start..=self.end).contains(&i) } }

impl Outline {
    pub fn is_empty(&self) -> bool { self.rows.is_empty() && self.cols.is_empty() && self.rows_collapsed.is_empty() && self.cols_collapsed.is_empty() }
    fn levels(&self, rows: bool) -> &BTreeMap<i32, u8> { if rows { &self.rows } else { &self.cols } }
    fn collapsed(&self, rows: bool) -> &BTreeSet<(i32, u8)> { if rows { &self.rows_collapsed } else { &self.cols_collapsed } }
    fn axis_mut(&mut self, rows: bool) -> (&mut BTreeMap<i32, u8>, &mut BTreeSet<(i32, u8)>) { if rows { (&mut self.rows, &mut self.rows_collapsed) } else { (&mut self.cols, &mut self.cols_collapsed) } }
    pub fn level(&self, rows: bool, i: i32) -> u8 { self.levels(rows).get(&i).copied().unwrap_or(0) }
    pub fn max_level(&self, rows: bool) -> u8 { self.levels(rows).values().copied().max().unwrap_or(0) }

    /// Every group, outer levels first: maximal runs at that level or deeper.
    pub fn groups(&self, rows: bool) -> Vec<Group> {
        let mut out = vec![];
        for level in 1..=self.max_level(rows) {
            let mut run: Option<(i32, i32)> = None;
            for (&i, &l) in self.levels(rows) {
                if l < level { continue }
                run = match run { Some((s, e)) if e + 1 == i => Some((s, i)), Some((s, e)) => { out.push(Group { level, start: s, end: e }); Some((i, i)) } None => Some((i, i)) };
            }
            if let Some((s, e)) = run { out.push(Group { level, start: s, end: e }); }
        }
        out
    }

    /// The row / column that carries a group's +/- button and `collapsed` flag.
    pub fn summary(&self, rows: bool, g: Group) -> i32 { if (rows && self.above) || (!rows && self.left) { g.start - 1 } else { g.end + 1 } }
    pub fn is_collapsed(&self, rows: bool, g: Group) -> bool { self.collapsed(rows).contains(&(self.summary(rows, g), g.level)) }
    pub(crate) fn folds(&self, rows: bool) -> Vec<Group> { if self.collapsed(rows).is_empty() { return vec![] } self.groups(rows).into_iter().filter(|g| self.is_collapsed(rows, *g)).collect() }
    /// The rows / columns written with `collapsed="1"`.
    fn flagged(&self, rows: bool) -> BTreeSet<i32> { self.collapsed(rows).iter().map(|c| c.0).collect() }

    /// Reading: which group each `collapsed` flag folds. Of nested ones
    /// sharing the summary, the outermost whose rows are all hidden.
    fn read_flags(&mut self, rows: bool, flags: BTreeSet<i32>, hidden: &BTreeSet<i32>) {
        let mut at: BTreeMap<i32, Vec<Group>> = BTreeMap::new();
        if !flags.is_empty() { for g in self.groups(rows) { at.entry(self.summary(rows, g)).or_default().push(g); } }
        let level = |s: &i32| match at.get(s).map(Vec::as_slice) {
            None | Some([]) => 0,
            Some([one]) => one.level,
            Some(nested @ [.., inner]) => nested.iter().find(|g| (g.start..=g.end).all(|i| hidden.contains(&i))).unwrap_or(inner).level,
        };
        let set = flags.iter().map(|s| (*s, level(s))).collect();
        *self.axis_mut(rows).1 = set;
    }

    /// Whether `i` sits inside a folded group.
    pub fn folded(&self, rows: bool, i: i32) -> bool { self.level(rows, i) > 0 && self.groups(rows).iter().any(|g| g.contains(i) && self.is_collapsed(rows, *g)) }

    /// Rows / columns inserted (`n` > 0) or deleted at `at`. Inserting
    /// inside a group widens it; a folded group stays folded wherever its
    /// summary goes. One that ran together with an open one is open now: the
    /// rows / columns it hid are returned.
    pub(crate) fn shift(&mut self, rows: bool, at: i32, n: i32) -> Vec<(i32, i32)> {
        let inherit = if n > 0 { self.level(rows, at - 1).min(self.level(rows, at)) } else { 0 };
        let folds = self.folds(rows);
        let own: BTreeSet<(i32, u8)> = folds.iter().map(|g| (self.summary(rows, *g), g.level)).collect();
        let (levels, collapsed) = self.axis_mut(rows);
        let moved = |i: i32| if i < at { Some(i) } else if n > 0 { Some(i + n) } else if i < at - n { None } else { Some(i + n) };
        *levels = levels.iter().filter_map(|(&i, &l)| moved(i).map(|i| (i, l))).collect();
        *collapsed = collapsed.difference(&own).filter_map(|&(i, l)| moved(i).map(|i| (i, l))).collect();
        if inherit > 0 { for i in at..at + n { levels.insert(i, inherit); } }
        if folds.is_empty() { return vec![] }
        // First and last row left of each folded group.
        let ends = |g: Group| (moved(g.start).unwrap_or(at), moved(g.end).unwrap_or(at - 1));
        let folded: BTreeSet<(i32, i32, u8)> = folds.into_iter().map(|g| { let (a, b) = ends(g); (a, b, g.level) }).collect();
        // Two folded ones that met make one.
        let whole = |g: &Group| { let mut i = g.start; for f in folded.iter().filter(|f| f.2 == g.level) { if f.0 == i { i = f.1 + 1; } } i > g.end };
        let now: Vec<(i32, u8)> = self.groups(rows).into_iter().filter(whole).map(|g| (self.summary(rows, g), g.level)).collect();
        self.axis_mut(rows).1.extend(now);
        let still = self.folds(rows);
        folded.into_iter().filter(|f| f.0 <= f.1 && !still.iter().any(|g| g.start <= f.0 && f.1 <= g.end)).map(|f| (f.0, f.1)).collect()
    }
}

/// 分类汇总 settings.
#[derive(Clone, Debug, PartialEq)]
pub struct Subtotal {
    /// 分类字段: the column whose changes start a new group.
    pub by: i32,
    /// SUBTOTAL function number (9 求和, 3 计数, 1 平均值, 4 最大值, 5 最小值, 6 乘积).
    pub func: u8,
    /// 选定汇总项.
    pub cols: Vec<i32>,
    /// 替换当前分类汇总.
    pub replace: bool,
    /// Words after the group's value ("汇总") and on the grand total ("总计").
    pub label: String,
    pub grand: String,
}

/// The SUBTOTAL functions offered: number, 中文, English, row word (中文, English), grand total (中文, English).
pub const SUBTOTAL_FUNCS: [(u8, &str, &str, &str, &str, &str, &str); 6] = [
    (9, "求和", "Sum", "汇总", "Total", "总计", "Grand Total"),
    (3, "计数", "Count", "计数", "Count", "总计数", "Grand Count"),
    (1, "平均值", "Average", "平均值", "Average", "总计平均值", "Grand Average"),
    (4, "最大值", "Max", "最大值", "Max", "总计最大值", "Grand Max"),
    (5, "最小值", "Min", "最小值", "Min", "总计最小值", "Grand Min"),
    (6, "乘积", "Product", "乘积", "Product", "总计乘积", "Grand Product"),
];

fn flag(v: Option<&str>) -> bool { v.is_some_and(|v| v == "1" || v == "true") }

/// Reading: the levels, collapsed flags and summary position of one sheet.
pub(crate) fn read_sheet(xml: &str, s: &mut SheetExt) {
    let Some(root) = parse(xml) else { return };
    let o = &mut s.outline;
    let (mut flags, mut hidden) = (BTreeSet::new(), BTreeSet::new());
    if let Some(pr) = root.child("sheetPr").and_then(|p| p.child("outlinePr")) {
        o.above = pr.attr("summaryBelow").is_some_and(|v| v == "0" || v == "false");
        o.left = pr.attr("summaryRight").is_some_and(|v| v == "0" || v == "false");
    }
    for col in root.child("cols").map(|c| c.children.iter().filter(|c| c.name == "col").collect::<Vec<_>>()).unwrap_or_default() {
        let (Some(a), Some(b)) = (col.attr("min").and_then(|v| v.parse::<i32>().ok()), col.attr("max").and_then(|v| v.parse::<i32>().ok())) else { continue };
        let level = col.attr("outlineLevel").and_then(|v| v.parse::<u8>().ok()).unwrap_or(0).min(MAX_LEVEL);
        let collapsed = flag(col.attr("collapsed"));
        if level == 0 && !collapsed { continue }
        for c in a.max(1)..=b.min(16384) {
            if level > 0 { o.cols.insert(c, level); }
            if collapsed { flags.insert(c); }
            if flag(col.attr("hidden")) { hidden.insert(c); }
        }
    }
    o.read_flags(false, std::mem::take(&mut flags), &std::mem::take(&mut hidden));
    let Some(data) = root.child("sheetData") else { return };
    let mut last = 0;
    for row in data.children.iter().filter(|r| r.name == "row") {
        let r = row.attr("r").and_then(|v| v.parse().ok()).unwrap_or(last + 1);
        last = r;
        let level = row.attr("outlineLevel").and_then(|v| v.parse::<u8>().ok()).unwrap_or(0).min(MAX_LEVEL);
        if level > 0 { o.rows.insert(r, level); }
        if flag(row.attr("collapsed")) { flags.insert(r); }
        if level > 0 && flag(row.attr("hidden")) { hidden.insert(r); }
    }
    o.read_flags(true, flags, &hidden);
}

/// `tag` (a start tag without its `>` / `/>`) with `name` set or removed.
pub(crate) fn set_attr(tag: &str, name: &str, value: Option<String>) -> String {
    let mut s = without_attr(tag, name);
    if let Some(v) = value { s.push_str(&format!(" {name}=\"{v}\"")); }
    s
}

/// The start tag of the element at `xml[a..]`: (text before `>`/`/>`, its end, self-closing).
pub(crate) fn start_tag(xml: &str, a: usize) -> (String, usize, bool) {
    let end = xml[a..].find('>').map_or(xml.len(), |e| a + e);
    let closed = xml[..end].ends_with('/');
    (xml[a..if closed { end - 1 } else { end }].trim_end().to_string(), end + 1, closed)
}

/// `<sheetPr>`'s `outlinePr` child set or removed (it goes before `pageSetUpPr`).
fn set_outline_pr(xml: &str, el: Option<&str>) -> String {
    let Some(start) = xml.find("<sheetPr") .filter(|&i| xml[i + 8..].starts_with([' ', '>', '/'])) else {
        return match el { Some(e) => crate::preserve::set_child(xml, "sheetPr", crate::preserve::SHEET_ORDER, Some(&format!("<sheetPr>{e}</sheetPr>"))), None => xml.to_string() };
    };
    let (open, after, closed) = start_tag(xml, start);
    if closed { return format!("{}{open}>{}</sheetPr>{}", &xml[..start], el.unwrap_or(""), &xml[after..]) }
    let Some(close) = xml[after..].find("</sheetPr>").map(|i| after + i) else { return xml.to_string() };
    let mut inner = xml[after..close].to_string();
    if let Some(i) = inner.find("<outlinePr") {
        let e = inner[i..].find("/>").map(|e| i + e + 2).filter(|&e| !inner[i..e].contains('>') || inner[i..e].ends_with("/>"));
        let e = e.or_else(|| inner[i..].find("</outlinePr>").map(|e| i + e + 12)).unwrap_or(inner.len());
        inner.replace_range(i..e, "");
    }
    if let Some(e) = el { let at = inner.find("<pageSetUpPr").unwrap_or(inner.len()); inner.insert_str(at, e); }
    format!("{}{inner}{}", &xml[..after], &xml[close..])
}

/// Saving: rewrite the outline attributes of sheets that have (or had) any.
pub(crate) fn apply(pkg: &mut Package, wb: &Workbook, rows: &mut crate::cells::Rows) {
    let Some(main) = pkg.main_part() else { return };
    for (name, part) in crate::preserve::sheet_parts(pkg, &main) {
        let (now, was) = (wb.x.sheet(&name).outline, wb.x_orig.sheet(&name).outline);
        if now.is_empty() && was.is_empty() && (now.above, now.left) == (was.above, was.left) { continue }
        let Some(sheet) = wb.sheet_names().iter().position(|n| *n == name).map(|i| i as u32) else { continue };
        if !(now.is_empty() && was.is_empty()) { rows.put(pkg, &part); }
        let Some(mut xml) = pkg.text(&part) else { continue };
        if (now.above, now.left) != (was.above, was.left) {
            let el = (now.above || now.left).then(|| format!("<outlinePr{}{}/>", if now.above { " summaryBelow=\"0\"" } else { "" }, if now.left { " summaryRight=\"0\"" } else { "" }));
            xml = set_outline_pr(&xml, el.as_deref());
        }
        if !(now.is_empty() && was.is_empty()) { xml = rows_xml(&xml, &now, wb, sheet); xml = cols_xml(&xml, &now, wb, sheet); }
        let (lr, lc) = (now.max_level(true), now.max_level(false));
        let format = (lr > 0 || lc > 0).then(|| format!("<sheetFormatPr defaultRowHeight=\"15\"{}{}/>", if lr > 0 { format!(" outlineLevelRow=\"{lr}\"") } else { String::new() }, if lc > 0 { format!(" outlineLevelCol=\"{lc}\"") } else { String::new() }));
        if format.is_some() || xml.contains("<sheetFormatPr") { xml = crate::preserve::set_child(&xml, "sheetFormatPr", crate::preserve::SHEET_ORDER, format.as_deref()); }
        pkg.put(&part, xml, None);
    }
}

fn rows_xml(xml: &str, o: &Outline, wb: &Workbook, sheet: u32) -> String {
    let Some(root) = parse(xml) else { return xml.to_string() };
    let Some(data) = root.child("sheetData") else { return xml.to_string() };
    let flagged = o.flagged(true);
    let attrs = |tag: &str, r: i32| set_attr(&set_attr(tag, "outlineLevel", (o.level(true, r) > 0).then(|| o.level(true, r).to_string())), "collapsed", flagged.contains(&r).then(|| "1".into()));
    let mut extra: Vec<i32> = o.rows.keys().chain(&flagged).copied().collect::<BTreeSet<_>>().into_iter().collect();
    let new_row = |r: i32| { let hidden = wb.model.get_model().is_row_hidden(sheet, r).unwrap_or(false); format!("{}{}/>", attrs(&format!("<row r=\"{r}\""), r), if hidden { " hidden=\"1\"" } else { "" }) };
    let (a, b) = data.span;
    let mut out = String::from("<sheetData>");
    let mut last = 0;
    for row in data.children.iter().filter(|r| r.name == "row") {
        let r = row.attr("r").and_then(|v| v.parse().ok()).unwrap_or(last + 1);
        last = r;
        while extra.first().is_some_and(|&e| e < r) { out += &new_row(extra.remove(0)); }
        extra.retain(|&e| e != r);
        let (open, after, closed) = start_tag(xml, row.span.0);
        let open = attrs(&open, r);
        out += &if closed { format!("{open}/>") } else { format!("{open}>{}", &xml[after..row.span.1]) };
    }
    for r in extra { out += &new_row(r); }
    out += "</sheetData>";
    let mut s = xml.to_string();
    s.replace_range(a..b, &out);
    s
}

fn cols_xml(xml: &str, o: &Outline, wb: &Workbook, sheet: u32) -> String {
    let Some(root) = parse(xml) else { return xml.to_string() };
    let flagged = o.flagged(false);
    let props = |c: i32| (o.level(false, c), flagged.contains(&c));
    let with = |tag: &str, (l, k): (u8, bool)| set_attr(&set_attr(tag, "outlineLevel", (l > 0).then(|| l.to_string())), "collapsed", k.then(|| "1".into()));
    // (min, max, start tag without min/max) of every column record, split where the outline changes.
    let mut items: Vec<(i32, i32, String)> = vec![];
    let mut covered = BTreeSet::new();
    for col in root.child("cols").map(|c| c.children.iter().filter(|c| c.name == "col").collect::<Vec<_>>()).unwrap_or_default() {
        let (Some(a), Some(b)) = (col.attr("min").and_then(|v| v.parse::<i32>().ok()), col.attr("max").and_then(|v| v.parse::<i32>().ok())) else { continue };
        let (open, _, _) = start_tag(xml, col.span.0);
        let rest = set_attr(&set_attr(&open, "min", None), "max", None);
        let interesting: Vec<i32> = o.cols.keys().chain(&flagged).copied().filter(|c| (a..=b).contains(c)).collect();
        let mut cuts: BTreeSet<i32> = BTreeSet::from([a]);
        for c in interesting { cuts.insert(c); if c < b { cuts.insert(c + 1); } }
        let cuts: Vec<i32> = cuts.into_iter().collect();
        for (k, &s) in cuts.iter().enumerate() {
            let e = cuts.get(k + 1).map_or(b, |n| n - 1);
            items.push((s, e, with(&rest, props(s))));
        }
        covered.extend(a..=b.min(16384));
    }
    for c in o.cols.keys().chain(&flagged).copied().collect::<BTreeSet<_>>() {
        if covered.contains(&c) { continue }
        let width = wb.model.get_column_width(sheet, c).ok().filter(|w| *w > 0.).unwrap_or(90.) / 9.;
        let hidden = wb.model.get_model().is_column_hidden(sheet, c).unwrap_or(false);
        items.push((c, c, with(&format!("<col width=\"{width}\"{}", if hidden { " hidden=\"1\"" } else { "" }), props(c))));
    }
    items.sort_by_key(|i| i.0);
    // Neighbours that ended up identical merge back.
    let mut merged: Vec<(i32, i32, String)> = vec![];
    for it in items { match merged.last_mut() { Some(l) if l.1 + 1 == it.0 && l.2 == it.2 => l.1 = it.1, _ => merged.push(it) } }
    let body: String = merged.iter().map(|(a, b, rest)| { let rest = rest.strip_prefix("<col").unwrap_or(rest); format!("<col min=\"{a}\" max=\"{b}\"{rest}/>") }).collect();
    crate::preserve::set_child(xml, "cols", crate::preserve::SHEET_ORDER, (!body.is_empty()).then(|| format!("<cols>{body}</cols>")).as_deref())
}

fn not_grouped() -> String { "所选内容没有分组 / The selection isn't grouped".into() }

impl Workbook {
    /// The sheet's 分级显示.
    pub fn outline(&self, sheet: u32) -> Outline { self.sheet_name(sheet).map(|n| self.x.sheet(&n).outline).unwrap_or_default() }
    fn outline_mut(&mut self, sheet: u32) -> Option<&mut Outline> { let n = self.sheet_name(sheet)?; Some(&mut self.x.sheet_mut(&n).outline) }

    pub(crate) fn is_hidden(&self, sheet: u32, rows: bool, i: i32) -> bool {
        if rows { self.model.get_model().is_row_hidden(sheet, i).unwrap_or(false) } else { self.model.get_model().is_column_hidden(sheet, i).unwrap_or(false) }
    }

    /// IronCalc moves a selection that gets hidden to a whole row / column;
    /// keep the selection and step the cursor past what was hidden: to a cell
    /// that still shows in it, or out of it when none does.
    pub(crate) fn set_hidden(&mut self, sheet: u32, rows: bool, a: i32, b: i32, hidden: bool) -> Result<(), String> {
        let v = self.model.get_selected_view();
        if rows { self.model.set_rows_hidden(sheet, a, b, hidden)? } else { self.model.set_columns_hidden(sheet, a, b, hidden)? }
        if hidden && v.sheet == sheet {
            let n = self.model.get_selected_view();
            let [r1, c1, r2, c2] = v.range;
            let (r1, c1, r2, c2) = (r1.min(r2), c1.min(c2), r1.max(r2), c1.max(c2));
            let (from, to, active, next) = if rows { (r1, r2, v.row, n.row) } else { (c1, c2, v.column, n.column) };
            let inside = if (a..=b).contains(&active) {
                Some(next).filter(|i| (b + 1..=to).contains(i)).or_else(|| (from..a).rev().find(|&i| !self.is_hidden(sheet, rows, i)))
            } else { Some(active) };
            let at = |i: i32| if rows { (i, v.column) } else { (v.row, i) };
            match inside {
                Some(i) => {
                    self.select((r1, c1), (r2, c2));
                    let _ = self.model.set_selected_cell(at(i).0, at(i).1);
                    let _ = self.model.set_selected_range(r1, c1, r2, c2);
                }
                None => self.select(at(next), at(next)),
            }
        }
        Ok(())
    }

    /// Hide what folded groups cover in `a..=b` and show the rest, but for
    /// hidden rows a filter leaves out; only rows / columns that change are
    /// touched (unhiding creates records).
    pub(crate) fn refresh_hidden(&mut self, sheet: u32, rows: bool, a: i32, b: i32) -> Result<(), String> {
        let o = self.outline(sheet);
        let folded = o.folds(rows);
        let filtered = if rows { self.filter_excluded(sheet) } else { BTreeSet::new() };
        let want = |i: i32| folded.iter().any(|g| g.contains(i));
        let settled = |wb: &Self, i: i32| { let hidden = wb.is_hidden(sheet, rows, i); hidden == want(i) || hidden && filtered.contains(&i) };
        let mut i = a.max(1);
        while i <= b {
            if settled(self, i) { i += 1; continue }
            let mut j = i;
            while j < b && want(j + 1) == want(i) && !settled(self, j + 1) { j += 1; }
            self.set_hidden(sheet, rows, i, j, want(i))?;
            i = j + 1;
        }
        Ok(())
    }

    /// 组合: one level deeper for rows (columns) `a..=b`.
    pub fn group(&mut self, sheet: u32, rows: bool, a: i32, b: i32) -> Result<(), String> {
        let o = self.outline_mut(sheet).ok_or("no sheet")?;
        if (a..=b).any(|i| o.level(rows, i) >= MAX_LEVEL) { return Err(format!("分组最多 {MAX_LEVEL} 级 / At most {MAX_LEVEL} outline levels")) }
        // The new group goes outside the ones it covers: they keep their fold a level down.
        let folds = o.folds(rows);
        let deeper: Vec<(i32, u8)> = folds.iter().filter(|g| a <= g.start && g.end <= b).map(|g| (o.summary(rows, *g), g.level)).collect();
        let (levels, set) = o.axis_mut(rows);
        for i in a..=b { *levels.entry(i).or_insert(0) += 1; }
        for c in &deeper { set.remove(c); }
        set.extend(deeper.iter().map(|&(s, l)| (s, l + 1)));
        if set.is_empty() { return Ok(()) }
        // One cut in two stays folded where its summary still is one (the widest group there).
        let now: Vec<(i32, u8)> = o.groups(rows).into_iter().map(|g| (o.summary(rows, g), g.level)).collect();
        let level: BTreeMap<i32, u8> = now.iter().rev().copied().collect();
        let set = o.collapsed(rows).iter().filter_map(|&(s, l)| if l == 0 || now.contains(&(s, l)) { Some((s, l)) } else { level.get(&s).map(|&l| (s, l)) }).collect();
        *o.axis_mut(rows).1 = set;
        // What such a one, or one the new group ran together with, no longer folds shows again.
        for g in folds.into_iter().filter(|g| g.start <= b + 1 && a <= g.end + 1) { self.refresh_hidden(sheet, rows, g.start, g.end)?; }
        Ok(())
    }

    /// 取消组合: one level shallower; what leaves a folded group shows again.
    pub fn ungroup(&mut self, sheet: u32, rows: bool, a: i32, b: i32) -> Result<(), String> {
        let o = self.outline_mut(sheet).ok_or("no sheet")?;
        if !(a..=b).any(|i| o.level(rows, i) > 0) { return Err(not_grouped()) }
        let folds = o.folds(rows);
        let (levels, _) = o.axis_mut(rows);
        for i in a..=b { if let Some(l) = levels.get_mut(&i) { *l -= 1; if *l == 0 { levels.remove(&i); } } }
        // A group wholly inside moves up a level or goes; what's left of any other stays folded, each part under its own summary.
        let kept = |g: &Group| folds.iter().any(|f| if a <= f.start && f.end <= b { (f.start, f.end, f.level) == (g.start, g.end, g.level + 1) } else { f.level == g.level && f.start <= g.start && g.end <= f.end });
        let set = o.groups(rows).into_iter().filter(kept).map(|g| (o.summary(rows, g), g.level)).collect();
        *o.axis_mut(rows).1 = set;
        self.refresh_hidden(sheet, rows, a, b)
    }

    /// Fold (隐藏明细) or unfold (显示明细) one group.
    pub fn set_group_collapsed(&mut self, sheet: u32, rows: bool, g: Group, collapsed: bool) -> Result<(), String> {
        let o = self.outline_mut(sheet).ok_or("no sheet")?;
        let s = (o.summary(rows, g), g.level);
        let (_, set) = o.axis_mut(rows);
        if collapsed { set.insert(s); } else { set.remove(&s); }
        self.refresh_hidden(sheet, rows, g.start, g.end)
    }

    /// 显示/隐藏明细 at a row (column): of the groups that hold it or whose
    /// summary it is, hides the innermost still open and shows the outermost folded.
    pub fn show_detail(&mut self, sheet: u32, rows: bool, at: i32, show: bool) -> Result<(), String> {
        let o = self.outline(sheet);
        let mut groups = o.groups(rows);
        groups.sort_by_key(|g| std::cmp::Reverse(g.level));
        let (folded, ends) = (|g: &&Group| o.is_collapsed(rows, **g), |g: &&Group| o.summary(rows, **g) == at);
        let g = if show { groups.iter().rev().find(|g| ends(g) && folded(g)).or_else(|| groups.iter().rev().find(|g| g.contains(at) && folded(g))) }
            else { groups.iter().find(|g| g.contains(at) && !folded(g)).or_else(|| groups.iter().find(|g| ends(g) && !folded(g))).or_else(|| groups.iter().find(ends)) };
        let g = *g.ok_or_else(not_grouped)?;
        self.set_group_collapsed(sheet, rows, g, !show)
    }

    /// The level buttons 1 … n+1: show levels below `level`, fold the rest.
    pub fn show_outline_level(&mut self, sheet: u32, rows: bool, level: u8) -> Result<(), String> {
        let o = self.outline_mut(sheet).ok_or("no sheet")?;
        let groups = o.groups(rows);
        let at = |g: &Group| (o.summary(rows, *g), g.level);
        let folded: Vec<(i32, u8)> = groups.iter().filter(|g| g.level >= level).map(at).collect();
        let open: Vec<(i32, u8)> = groups.iter().filter(|g| g.level < level).map(at).collect();
        let (levels, set) = o.axis_mut(rows);
        for s in open { set.remove(&s); }
        set.extend(folded);
        let (Some(&a), Some(&b)) = (levels.keys().next(), levels.keys().last()) else { return Ok(()) };
        self.refresh_hidden(sheet, rows, a, b)
    }

    /// 清除分级显示: every group goes and everything it folded shows again.
    pub fn clear_outline(&mut self, sheet: u32) -> Result<(), String> {
        let old = self.outline(sheet);
        if old.rows.is_empty() && old.cols.is_empty() { return Err(not_grouped()) }
        let o = self.outline_mut(sheet).ok_or("no sheet")?;
        let (above, left) = (o.above, o.left);
        *o = Outline { above, left, ..Default::default() };
        // With no folded group left, refreshing shows what the groups hid.
        let filtered = self.filter_excluded(sheet);
        for (rows, keys) in [(true, &old.rows), (false, &old.cols)] {
            let (Some(&a), Some(&b)) = (keys.keys().next(), keys.keys().last()) else { continue };
            let summaries: Vec<i32> = old.groups(rows).iter().map(|g| old.summary(rows, *g)).collect();
            let (a, b) = (summaries.iter().copied().fold(a, i32::min), summaries.iter().copied().fold(b, i32::max));
            for i in a.max(1)..=b { if old.folded(rows, i) && self.is_hidden(sheet, rows, i) && !(rows && filtered.contains(&i)) { self.set_hidden(sheet, rows, i, i, false)?; } }
        }
        Ok(())
    }

    /// Rows inserted with everything anchored to cells following.
    pub fn insert_rows_at(&mut self, sheet: u32, at: i32, n: i32) -> Result<(), String> {
        self.model.insert_rows(sheet, at, n)?;
        self.dv_adjust_ranges(sheet, true, at, n, true);
        self.comments_adjust(sheet, true, at, n, true);
        self.x_adjust(sheet, true, at, n, true);
        Ok(())
    }

    /// Rows deleted, likewise. A table that would be left without data keeps a blank row.
    pub fn delete_rows_at(&mut self, sheet: u32, at: i32, n: i32) -> Result<(), String> {
        let keep = self.emptied_tables(sheet, at, at + n - 1);
        if keep.is_empty() { return self.take_rows(sheet, at, n) }
        self.all_or_nothing(|wb| wb.empty_tables(sheet, (at, at + n - 1), &keep))
    }

    pub(crate) fn take_rows(&mut self, sheet: u32, at: i32, n: i32) -> Result<(), String> {
        self.model.delete_rows(sheet, at, n)?;
        self.dv_adjust_ranges(sheet, true, at, n, false);
        self.comments_adjust(sheet, true, at, n, false);
        self.x_adjust(sheet, true, at, n, false);
        Ok(())
    }

    /// 分类汇总 over `range` (header row first): a SUBTOTAL row under each
    /// run of equal 分类字段 values, a grand total, and the groups. Returns
    /// the grown range.
    pub fn subtotal(&mut self, sheet: u32, range: Rect, spec: &Subtotal) -> Result<Rect, String> {
        self.all_or_nothing(|wb| wb.add_subtotals(sheet, range, spec))
    }

    fn add_subtotals(&mut self, sheet: u32, range: Rect, spec: &Subtotal) -> Result<Rect, String> {
        // Everything is checked before old subtotals go: a refused request changes nothing.
        let (r1, c1, r2, c2) = range;
        if r2 <= r1 { return Err("需要标题行和至少一行数据 / Needs a header row and at least one data row".into()) }
        if !(c1..=c2).contains(&spec.by) || spec.cols.is_empty() || spec.cols.iter().any(|c| !(c1..=c2).contains(c)) { return Err("请选择分类字段和汇总项 / Choose the field and the columns to total".into()) }
        if !SUBTOTAL_FUNCS.iter().any(|f| f.0 == spec.func) { return Err("unknown function".into()) }
        let total_row = |wb: &Self, r: i32| (c1..=c2).any(|c| wb.model.get_cell_content(sheet, r, c).is_ok_and(|f| f.starts_with('=') && calls_subtotal(&f)));
        if (r1 + 1..=r2).all(|r| total_row(self, r)) { return Err("没有可汇总的数据行 / No data rows to total".into()) }
        let range = if spec.replace { self.remove_subtotals(sheet, range).unwrap_or(range) } else { range };
        let (r1, c1, r2, c2) = range;
        if r2 <= r1 { return Err("需要标题行和至少一行数据 / Needs a header row and at least one data row".into()) }
        let key = |wb: &Self, r: i32| wb.model.get_formatted_cell_value(sheet, r, spec.by).unwrap_or_default();
        // Runs of equal values; existing SUBTOTAL rows end a run, and their
        // presence makes this a nested 分类汇总 inside the old groups.
        let summary = |wb: &Self, r: i32| (c1..=c2).any(|c| wb.model.get_cell_content(sheet, r, c).is_ok_and(|f| f.starts_with('=') && calls_subtotal(&f)));
        let mut runs: Vec<(i32, i32, String)> = vec![];
        let mut nested = false;
        let mut cur: Option<(i32, i32, String)> = None;
        for r in r1 + 1..=r2 {
            if summary(self, r) { nested = true; runs.extend(cur.take()); continue }
            let k = key(self, r);
            match &mut cur { Some((_, e, kk)) if *kk == k => *e = r, _ => { runs.extend(cur.take()); cur = Some((r, r, k)) } }
        }
        runs.extend(cur);
        if runs.is_empty() { return Err("没有可汇总的数据行 / No data rows to total".into()) }
        let formula = |c: i32, a: i32, b: i32| { let n = column_name(c); format!("=SUBTOTAL({},{n}{a}:{n}{b})", spec.func) };
        for (s, e, k) in runs.iter().rev() {
            self.insert_rows_at(sheet, e + 1, 1)?;
            self.model.set_user_input(sheet, e + 1, spec.by, &format!("{k} {}", spec.label))?;
            for &c in spec.cols.iter().filter(|c| **c != spec.by) { self.model.set_user_input(sheet, e + 1, c, &formula(c, *s, *e))?; }
        }
        let last = r2 + runs.len() as i32;
        self.insert_rows_at(sheet, last + 1, 1)?;
        self.model.set_user_input(sheet, last + 1, spec.by, &spec.grand)?;
        for &c in spec.cols.iter().filter(|c| **c != spec.by) { self.model.set_user_input(sheet, last + 1, c, &formula(c, r1 + 1, last))?; }
        // The grand total doesn't belong to any group it might have inherited.
        if let Some(o) = self.outline_mut(sheet) { o.rows.remove(&(last + 1)); }
        // Fresh: details 2, subtotal rows 1, grand total 0. Nested: the new
        // subtotal rows take their details' old level and the details go one deeper.
        if !nested { self.group(sheet, true, r1 + 1, last)?; }
        for (i, (s, e, _)) in runs.iter().enumerate() {
            let (s, e) = (s + i as i32, e + i as i32);
            if nested && let Some(o) = self.outline_mut(sheet) { match o.level(true, s) { 0 => o.rows.remove(&(e + 1)), l => o.rows.insert(e + 1, l) }; }
            self.group(sheet, true, s, e)?;
        }
        self.auto_evaluate();
        Ok((r1, c1, last + 1, c2))
    }

    /// 全部删除: the SUBTOTAL rows in `range` (a formula calling it, not
    /// `"SUBTOTAL("` as text) and its row groups go.
    pub fn remove_subtotals(&mut self, sheet: u32, range: Rect) -> Result<Rect, String> {
        let (r1, c1, r2, c2) = range;
        let rows: Vec<i32> = (r1..=r2).filter(|&r| (c1..=c2).any(|c| self.model.get_cell_content(sheet, r, c).is_ok_and(|f| f.starts_with('=') && calls_subtotal(&f)))).collect();
        let o = self.outline(sheet);
        if rows.is_empty() && !(r1..=r2).any(|r| o.level(true, r) > 0) { return Err("所选区域没有分类汇总 / No subtotals here".into()) }
        for &r in rows.iter().rev() { self.delete_rows_at(sheet, r, 1)?; }
        let r2 = r2 - rows.len() as i32;
        let o = self.outline_mut(sheet).ok_or("no sheet")?;
        o.rows.retain(|r, _| !(r1..=r2 + 1).contains(r));
        o.rows_collapsed.retain(|(r, _)| !(r1 - 1..=r2 + 1).contains(r));
        self.refresh_hidden(sheet, true, r1, r2.max(r1))?;
        self.auto_evaluate();
        Ok((r1, c1, r2, c2))
    }
}

/// Whether formula `f` calls SUBTOTAL: the name outside "strings" and
/// 'sheet names', not the tail of a longer one.
fn calls_subtotal(f: &str) -> bool {
    let (b, up) = (f.as_bytes(), f.to_ascii_uppercase());
    let (mut i, mut quote) = (0, None);
    while i < b.len() {
        match (quote, b[i]) {
            (Some(q), c) if c == q => { if b.get(i + 1) == Some(&q) { i += 1 } else { quote = None } }
            (Some(_), _) => {}
            (None, c @ (b'"' | b'\'')) => quote = Some(c),
            (None, _) if up.as_bytes()[i..].starts_with(b"SUBTOTAL(") && (i == 0 || !(b[i - 1].is_ascii_alphanumeric() || matches!(b[i - 1], b'_' | b'.'))) => return true,
            _ => {}
        }
        i += 1;
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use pureoffice_opc::FileKind;

    fn sales() -> Workbook {
        let mut wb = Workbook::new("outline");
        let rows = [["地区", "产品", "金额"], ["东", "甲", "10"], ["东", "乙", "20"], ["西", "甲", "5"], ["西", "乙", "7"], ["西", "丙", "1"], ["北", "甲", "4"]];
        wb.fill(0, &rows.iter().map(|r| r.iter().map(|s| s.to_string()).collect()).collect::<Vec<_>>()).unwrap();
        wb
    }

    #[test]
    fn groups_nest_fold_show_levels_and_ungroup() {
        let mut wb = sales();
        wb.group(0, true, 2, 7).unwrap();
        wb.group(0, true, 2, 3).unwrap();
        wb.group(0, true, 5, 6).unwrap();
        let o = wb.outline(0);
        assert_eq!(o.groups(true), vec![Group { level: 1, start: 2, end: 7 }, Group { level: 2, start: 2, end: 3 }, Group { level: 2, start: 5, end: 6 }]);
        assert_eq!(o.max_level(true), 2);
        let hidden = |wb: &Workbook| (1..=9).filter(|&r| wb.model.get_model().is_row_hidden(0, r).unwrap()).collect::<Vec<_>>();
        wb.show_outline_level(0, true, 2).unwrap();
        assert_eq!(hidden(&wb), vec![2, 3, 5, 6]);
        assert!(wb.outline(0).rows_collapsed.contains(&(4, 2)) && wb.outline(0).rows_collapsed.contains(&(7, 2)));
        wb.show_outline_level(0, true, 1).unwrap();
        assert_eq!(hidden(&wb), vec![2, 3, 4, 5, 6, 7]);
        // Unfolding the outer group keeps the inner ones folded.
        wb.set_group_collapsed(0, true, Group { level: 1, start: 2, end: 7 }, false).unwrap();
        assert_eq!(hidden(&wb), vec![2, 3, 5, 6]);
        wb.show_detail(0, true, 4, true).unwrap();
        assert_eq!(hidden(&wb), vec![5, 6]);
        wb.show_detail(0, true, 2, false).unwrap();
        assert_eq!(hidden(&wb), vec![2, 3, 5, 6]);
        wb.show_outline_level(0, true, 3).unwrap();
        assert!(hidden(&wb).is_empty());
        wb.show_outline_level(0, true, 2).unwrap();
        wb.ungroup(0, true, 5, 6).unwrap();
        assert_eq!(hidden(&wb), vec![2, 3]);
        assert_eq!(wb.outline(0).level(true, 5), 1);
        assert!(wb.group(0, true, 1, 1).is_ok() && (0..6).all(|_| wb.group(0, true, 1, 1).is_ok()));
        assert!(wb.group(0, true, 1, 1).is_err());
        wb.clear_outline(0).unwrap();
        assert!(wb.outline(0).is_empty() && hidden(&wb).is_empty());
        assert!(wb.ungroup(0, true, 2, 3).is_err());
    }

    #[test]
    fn unfolding_leaves_the_rows_filters_hide() {
        use std::collections::HashSet;
        let hidden = |wb: &Workbook| (1..=9).filter(|&r| wb.model.get_model().is_row_hidden(0, r).unwrap()).collect::<Vec<_>>();
        let only = |s: &str| Some(HashSet::from([s.to_string()]));
        let g = Group { level: 1, start: 2, end: 5 };
        // Whichever way the group opens or goes, rows 2, 3 and 7 stay filtered out.
        let check = |wb: &mut Workbook| {
            assert_eq!(hidden(wb), [2, 3, 7]);
            wb.group(0, true, 2, 5).unwrap();
            wb.set_group_collapsed(0, true, g, true).unwrap();
            assert_eq!(hidden(wb), [2, 3, 4, 5, 7]);
            wb.set_group_collapsed(0, true, g, false).unwrap();
            assert_eq!(hidden(wb), [2, 3, 7]);
            wb.show_outline_level(0, true, 1).unwrap();
            wb.show_outline_level(0, true, 2).unwrap();
            assert_eq!(hidden(wb), [2, 3, 7]);
            wb.show_outline_level(0, true, 1).unwrap();
            wb.ungroup(0, true, 2, 5).unwrap();
            assert_eq!(hidden(wb), [2, 3, 7]);
            wb.group(0, true, 2, 5).unwrap();
            wb.show_outline_level(0, true, 1).unwrap();
            wb.clear_outline(0).unwrap();
            assert_eq!(hidden(wb), [2, 3, 7]);
            wb.group(0, true, 2, 5).unwrap();
            wb.show_outline_level(0, true, 1).unwrap();
            wb.remove_subtotals(0, (1, 1, 7, 3)).unwrap();
            assert_eq!(hidden(wb), [2, 3, 7]);
        };
        // The sheet's own filter, as set and as read back.
        let mut wb = sales();
        wb.select((1, 1), (1, 1));
        wb.toggle_filter().unwrap();
        wb.filter_values(1, only("西")).unwrap();
        let mut back = Workbook::open(&wb.save(FileKind::Xlsx).unwrap(), FileKind::Xlsx, "outline").unwrap();
        check(&mut wb);
        check(&mut back);
        // A row hidden by hand is no filter's: it shows with the rest.
        wb.model.set_rows_hidden(0, 4, 4, true).unwrap();
        wb.group(0, true, 2, 5).unwrap();
        wb.set_group_collapsed(0, true, g, true).unwrap();
        wb.set_group_collapsed(0, true, g, false).unwrap();
        assert_eq!(hidden(&wb), [2, 3, 7]);
        // A table's filter.
        let mut wb = sales();
        let i = wb.create_table(0, (1, 1, 7, 3), true, "TableStyleMedium2", "Table", "Column").unwrap();
        wb.filter_table = Some(wb.x.tables[i].name.clone());
        wb.filter_values(1, only("西")).unwrap();
        wb.filter_table = None;
        check(&mut wb);
        // An in-place 高级筛选, whose rows move with the sheet.
        let mut wb = sales();
        for (r, v) in [(1, "地区"), (2, "西")] { wb.model.set_user_input(0, r, 5, v).unwrap(); }
        wb.advanced_filter(0, (1, 1, 7, 3), (0, (1, 5, 2, 5)), None, false).unwrap();
        check(&mut wb);
        wb.insert_rows_at(0, 1, 1).unwrap();
        wb.delete_rows_at(0, 3, 1).unwrap();
        wb.group(0, true, 2, 5).unwrap();
        wb.set_group_collapsed(0, true, g, true).unwrap();
        wb.set_group_collapsed(0, true, g, false).unwrap();
        assert_eq!(hidden(&wb), [3, 7]);
        wb.clear_advanced_filter(0).unwrap();
        assert!(hidden(&wb).is_empty());
    }

    /// Rows 2–6 and, inside, 4–6: both end above row 7, each folds on its own.
    #[test]
    fn nested_groups_with_one_summary_row_fold_separately() {
        let hidden = |wb: &Workbook| (1..=9).filter(|&r| wb.model.get_model().is_row_hidden(0, r).unwrap()).collect::<Vec<_>>();
        let (outer, inner) = (Group { level: 1, start: 2, end: 6 }, Group { level: 2, start: 4, end: 6 });
        let mut wb = sales();
        wb.group(0, true, 2, 6).unwrap();
        wb.group(0, true, 4, 6).unwrap();
        assert_eq!(wb.outline(0).groups(true), [outer, inner]);
        let folds = |wb: &Workbook| { let o = wb.outline(0); (o.is_collapsed(true, outer), o.is_collapsed(true, inner)) };
        wb.show_outline_level(0, true, 2).unwrap();
        assert_eq!((hidden(&wb), folds(&wb)), (vec![4, 5, 6], (false, true)));
        // Saved and read back, the hidden rows tell which one the row's flag means.
        let again = |wb: &Workbook| Workbook::open(&wb.save(FileKind::Xlsx).unwrap(), FileKind::Xlsx, "outline").unwrap();
        assert_eq!((hidden(&again(&wb)), folds(&again(&wb))), (vec![4, 5, 6], (false, true)));
        wb.set_group_collapsed(0, true, inner, false).unwrap();
        wb.set_group_collapsed(0, true, outer, true).unwrap();
        assert_eq!((hidden(&again(&wb)), folds(&again(&wb))), (vec![2, 3, 4, 5, 6], (true, false)));
        // At the summary row: hiding takes the inner one first, showing the outer one.
        wb.set_group_collapsed(0, true, outer, false).unwrap();
        assert!(hidden(&wb).is_empty());
        wb.show_detail(0, true, 7, false).unwrap();
        assert_eq!(hidden(&wb), vec![4, 5, 6]);
        wb.show_detail(0, true, 7, false).unwrap();
        assert_eq!(folds(&wb), (true, true));
        wb.show_detail(0, true, 7, true).unwrap();
        assert_eq!((hidden(&wb), folds(&wb)), (vec![4, 5, 6], (false, true)));
        // Rows above move both along.
        wb.insert_rows_at(0, 3, 1).unwrap();
        assert_eq!(wb.outline(0).rows_collapsed, [(8, 2)].into());
        wb.delete_rows_at(0, 3, 1).unwrap();
        // One more group around them, and off again: the fold stays with its group.
        wb.group(0, true, 1, 6).unwrap();
        assert_eq!(wb.outline(0).rows_collapsed, [(7, 3)].into());
        wb.ungroup(0, true, 1, 6).unwrap();
        assert_eq!((hidden(&wb), folds(&wb)), (vec![4, 5, 6], (false, true)));
        // Ungrouping the folded one shows its rows and leaves the other open.
        wb.ungroup(0, true, 4, 6).unwrap();
        assert_eq!((hidden(&wb), wb.outline(0).rows_collapsed.len()), (vec![], 0));
        // A group cutting into a folded one: what still ends at its summary stays folded.
        wb.group(0, true, 4, 6).unwrap();
        wb.set_group_collapsed(0, true, outer, true).unwrap();
        wb.group(0, true, 5, 8).unwrap();
        assert_eq!(wb.outline(0).groups(true), [Group { end: 8, ..outer }, inner, Group { level: 3, start: 5, end: 6 }]);
        assert_eq!((hidden(&wb), wb.outline(0).rows_collapsed), (vec![4, 5, 6], [(7, 2)].into()));
        // The same for columns.
        wb.group(0, false, 2, 5).unwrap();
        wb.group(0, false, 4, 5).unwrap();
        wb.show_outline_level(0, false, 2).unwrap();
        let back = again(&wb);
        assert_eq!(back.outline(0).cols_collapsed, [(6, 2)].into());
        assert_eq!((2..=5).filter(|&c| back.model.get_model().is_column_hidden(0, c).unwrap()).collect::<Vec<_>>(), [4, 5]);
    }

    /// Nothing stays hidden without a folded group that can show it again.
    #[test]
    fn parts_of_a_folded_group_stay_folded_and_can_be_opened() {
        let hidden = |wb: &Workbook| (1..=12).filter(|&r| wb.model.get_model().is_row_hidden(0, r).unwrap()).collect::<Vec<_>>();
        let folded = |from: i32, to: i32| { let mut wb = sales();wb.group(0, true, from, to).unwrap();wb.set_group_collapsed(0, true, Group { level: 1, start: from, end: to }, true).unwrap();wb };
        // Every hidden row lies in a folded group; opening them one after another shows it all.
        let opens = |mut wb: Workbook| {
            let o = wb.outline(0);
            assert_eq!(hidden(&wb), (1..=12).filter(|&r| o.folded(true, r)).collect::<Vec<_>>());
            let back = Workbook::open(&wb.save(FileKind::Xlsx).unwrap(), FileKind::Xlsx, "outline").unwrap();
            assert_eq!((back.outline(0), hidden(&back)), (o.clone(), hidden(&wb)));
            for g in o.folds(true) { wb.show_detail(0, true, o.summary(true, g), true).unwrap(); }
            assert!(hidden(&wb).is_empty(), "{:?}", wb.outline(0));
        };
        // The end, the start and the middle taken out.
        for (a, b, left, flags) in [(4, 5, vec![2, 3], vec![(4, 1)]), (2, 3, vec![4, 5], vec![(6, 1)]), (3, 4, vec![2, 5], vec![(3, 1), (6, 1)]), (5, 9, vec![2, 3, 4], vec![(5, 1)]), (2, 5, vec![], vec![])] {
            let mut wb = folded(2, 5);
            wb.ungroup(0, true, a, b).unwrap();
            assert_eq!((hidden(&wb), wb.outline(0).rows_collapsed), (left, flags.into_iter().collect()), "{a}..{b}");
            opens(wb);
        }
        // Summaries above; and one group folded inside another.
        let mut wb = sales();
        wb.outline_mut(0).unwrap().above = true;
        wb.group(0, true, 2, 5).unwrap();
        wb.set_group_collapsed(0, true, Group { level: 1, start: 2, end: 5 }, true).unwrap();
        wb.ungroup(0, true, 2, 3).unwrap();
        assert_eq!((hidden(&wb), wb.outline(0).rows_collapsed), (vec![4, 5], [(3, 1)].into()));
        opens(wb);
        let mut wb = folded(3, 6);
        wb.group(0, true, 2, 9).unwrap();
        wb.ungroup(0, true, 6, 6).unwrap();
        assert_eq!((hidden(&wb), wb.outline(0).rows_collapsed), (vec![3, 4, 5], [(6, 2)].into()));
        opens(wb);
        // One the next group runs on from.
        let mut wb = folded(2, 3);
        wb.group(0, true, 4, 5).unwrap();
        assert_eq!((hidden(&wb), wb.outline(0).rows_collapsed.len()), (vec![], 0));
        // A row shown by hand in another folded group stays shown.
        let mut wb = folded(2, 3);
        wb.model.set_rows_hidden(0, 3, 3, false).unwrap();
        wb.group(0, true, 8, 9).unwrap();
        wb.insert_rows_at(0, 6, 1).unwrap();
        assert_eq!(hidden(&wb), [2]);
        // Columns.
        let mut wb = sales();
        wb.group(0, false, 2, 5).unwrap();
        wb.show_outline_level(0, false, 1).unwrap();
        wb.ungroup(0, false, 4, 5).unwrap();
        assert_eq!((wb.outline(0).cols_collapsed, (1..=6).filter(|&c| wb.is_hidden(0, false, c)).collect::<Vec<_>>()), ([(4, 1)].into(), vec![2, 3]));
        // The row between two groups goes: with an open one it opens, with a folded one it stays.
        for fold in [false, true] {
            let mut wb = folded(2, 3);
            wb.group(0, true, 5, 6).unwrap();
            wb.set_group_collapsed(0, true, Group { level: 1, start: 5, end: 6 }, fold).unwrap();
            wb.delete_rows_at(0, 4, 1).unwrap();
            assert_eq!(wb.outline(0).groups(true), [Group { level: 1, start: 2, end: 5 }]);
            assert_eq!(hidden(&wb), if fold { vec![2, 3, 4, 5] } else { vec![] });
            opens(wb);
        }
    }

    #[test]
    fn inserted_rows_widen_groups_and_deleted_rows_shrink_them() {
        let mut wb = sales();
        wb.group(0, true, 3, 5).unwrap();
        wb.set_group_collapsed(0, true, Group { level: 1, start: 3, end: 5 }, true).unwrap();
        wb.insert_rows_at(0, 4, 2).unwrap();
        assert_eq!(wb.outline(0).groups(true), vec![Group { level: 1, start: 3, end: 7 }]);
        assert!(wb.outline(0).rows_collapsed.contains(&(8, 1)));
        wb.insert_rows_at(0, 3, 1).unwrap();
        assert_eq!(wb.outline(0).groups(true), vec![Group { level: 1, start: 4, end: 8 }]);
        wb.delete_rows_at(0, 5, 2).unwrap();
        assert_eq!(wb.outline(0).groups(true), vec![Group { level: 1, start: 4, end: 6 }]);
        assert!(wb.outline(0).rows_collapsed.contains(&(7, 1)));
        // A row put in where the summary was, or the summary deleted: still folded.
        wb.insert_rows_at(0, 7, 1).unwrap();
        assert_eq!(wb.outline(0).flagged(true), [7].into());
        wb.delete_rows_at(0, 7, 2).unwrap();
        assert!(wb.outline(0).is_collapsed(true, Group { level: 1, start: 4, end: 6 }));
        wb.group(0, false, 2, 3).unwrap();
        wb.x_adjust(0, false, 1, 1, true);
        assert_eq!(wb.outline(0).groups(false), vec![Group { level: 1, start: 3, end: 4 }]);
    }

    #[test]
    fn outline_levels_collapsed_flags_and_summary_position_round_trip() {
        let mut wb = sales();
        wb.group(0, true, 2, 6).unwrap();
        wb.group(0, true, 3, 4).unwrap();
        wb.group(0, true, 30, 31).unwrap();
        wb.set_group_collapsed(0, true, Group { level: 2, start: 3, end: 4 }, true).unwrap();
        wb.group(0, false, 2, 3).unwrap();
        wb.model.set_columns_width(0, 2, 2, 180.).unwrap();
        wb.set_group_collapsed(0, false, Group { level: 1, start: 2, end: 3 }, true).unwrap();
        let bytes = wb.save(FileKind::Xlsx).unwrap();
        let pkg = Package::read(&bytes).unwrap();
        let xml = pkg.text("xl/worksheets/sheet1.xml").unwrap();
        assert!(xml.contains("outlineLevelRow=\"2\"") && xml.contains("outlineLevelCol=\"1\""), "{xml}");
        assert!(xml.contains("<row r=\"30\" outlineLevel=\"1\"/>"), "{xml}");
        assert!(xml.contains("<col min=\"2\" max=\"2\" width=\"20\" customWidth=\"1\" hidden=\"1\" outlineLevel=\"1\"/>"), "{xml}");
        let back = Workbook::open(&bytes, FileKind::Xlsx, "outline").unwrap();
        assert_eq!(back.outline(0), wb.outline(0));
        assert!(back.model.get_model().is_row_hidden(0, 3).unwrap() && back.model.get_model().is_column_hidden(0, 2).unwrap() && back.model.get_model().is_column_hidden(0, 3).unwrap());
        assert!(xml.contains("<col min=\"4\" max=\"4\"") && xml.contains("collapsed=\"1\""), "{xml}");
        // Summary rows above: written into sheetPr and read back.
        let mut above = Workbook::open(&bytes, FileKind::Xlsx, "outline").unwrap();
        let name = above.sheet_name(0).unwrap();
        above.x.sheet_mut(&name).outline.above = true;
        let bytes = above.save(FileKind::Xlsx).unwrap();
        assert!(Package::read(&bytes).unwrap().text("xl/worksheets/sheet1.xml").unwrap().contains("<sheetPr><outlinePr summaryBelow=\"0\"/></sheetPr>"));
        let again = Workbook::open(&bytes, FileKind::Xlsx, "outline").unwrap();
        assert!(again.outline(0).above);
        assert_eq!(again.outline(0).rows, wb.outline(0).rows);
        // Clearing the outline removes the attributes on the next save.
        let mut cleared = Workbook::open(&bytes, FileKind::Xlsx, "outline").unwrap();
        cleared.clear_outline(0).unwrap();
        let xml = Package::read(&cleared.save(FileKind::Xlsx).unwrap()).unwrap().text("xl/worksheets/sheet1.xml").unwrap();
        assert!(!xml.contains("outlineLevel") && !xml.contains("collapsed="), "{xml}");
        assert!(!cleared.compatibility_report(FileKind::Xls).issues.iter().any(|i| i.code == "sheet.outline"));
        assert!(again.compatibility_report(FileKind::Xls).issues.iter().any(|i| i.code == "sheet.outline"));
    }

    #[test]
    fn only_real_subtotal_calls_mark_subtotal_rows() {
        for (f, yes) in [("=SUBTOTAL(9,C2:C4)", true), ("=1+subtotal(3,A:A)", true), ("='SUBTOTAL(x'!A1+SUBTOTAL(9,B2)", true), ("=\"SUBTOTAL(\"", false), ("=\"a\"\"SUBTOTAL(\"", false), ("='SUBTOTAL(x'!A1", false), ("=MYSUBTOTAL(1)", false), ("=\"中文\"&\"文\"", false)] {
            assert_eq!(calls_subtotal(f), yes, "{f}");
        }
        // A row whose formula only spells it in a string stays.
        let mut wb = sales();
        wb.model.set_user_input(0, 3, 3, "=\"SUBTOTAL(\"").unwrap();
        wb.model.evaluate();
        assert!(wb.remove_subtotals(0, (1, 1, 7, 3)).is_err(), "no subtotals here");
        assert_eq!(wb.model.get_formatted_cell_value(0, 3, 1).unwrap(), "东");
    }

    /// A total that would land under a merged cell: no row of the ones
    /// already put in stays.
    /// 手动计算: subtotals get their results, other formulas wait for F9.
    #[test]
    fn subtotals_leave_other_formulas_alone_in_manual_mode() {
        use crate::calcmode::CalcMode;
        let mut wb = sales();
        wb.model.new_sheet().unwrap();
        // One on another sheet, one beside the list.
        for (s, r, c, v) in [(1, 1, 1, "1"), (1, 1, 2, "=A1*10"), (0, 1, 6, "=Sheet2!A1*10")] { wb.model.set_user_input(s, r, c, v).unwrap(); }
        wb.model.evaluate();
        wb.set_calc_mode(CalcMode::Manual);
        wb.model.set_user_input(1, 1, 1, "5").unwrap();
        let text = |wb: &Workbook, s: u32, r: i32, c: i32| wb.model.get_formatted_cell_value(s, r, c).unwrap();
        let spec = Subtotal { by: 1, func: 9, cols: vec![3], replace: true, label: "汇总".into(), grand: "总计".into() };
        let range = wb.subtotal(0, (1, 1, 7, 3), &spec).unwrap();
        assert_eq!([4, 8, 10, 11].map(|r| text(&wb, 0, r, 3)), ["30", "13", "4", "47"]);
        assert_eq!((text(&wb, 1, 1, 2), text(&wb, 0, 1, 6)), ("10".into(), "10".into()));
        wb.remove_subtotals(0, range).unwrap();
        assert_eq!((text(&wb, 1, 1, 2), text(&wb, 0, 1, 6)), ("10".into(), "10".into()));
        wb.recalc().unwrap();
        assert_eq!((text(&wb, 1, 1, 2), text(&wb, 0, 1, 6)), ("50".into(), "50".into()));
    }

    #[test]
    fn a_refused_subtotal_changes_nothing() {
        let mut wb = Workbook::new("merged");
        for (r, row) in [["地区", "金额"], ["东", "1"], ["西", ""], ["北", "3"]].iter().enumerate() { for (c, v) in row.iter().enumerate() { wb.model.set_user_input(0, r as i32 + 1, c as i32 + 1, v).unwrap(); } }
        wb.model.merge_cells(&crate::calc::expressions::types::Area { sheet: 0, row: 2, column: 2, width: 1, height: 2 }).unwrap();
        wb.select((1, 1), (4, 2));
        let all = |wb: &Workbook| ((1..=9).flat_map(|r| (1..=2).map(move |c| wb.model.get_cell_content(0, r, c).unwrap())).collect::<Vec<_>>(), wb.selection(), wb.outline(0).rows);
        let before = all(&wb);
        let spec = Subtotal { by: 1, func: 9, cols: vec![2], replace: true, label: "汇总".into(), grand: "总计".into() };
        assert!(wb.subtotal(0, (1, 1, 4, 2), &spec).unwrap_err().contains("merged cell"));
        assert_eq!(all(&wb), before);
    }

    #[test]
    fn subtotals_insert_rows_formulas_groups_and_go_away_again() {
        let mut wb = sales();
        let spec = Subtotal { by: 1, func: 9, cols: vec![3], replace: true, label: "汇总".into(), grand: "总计".into() };
        let range = wb.subtotal(0, (1, 1, 7, 3), &spec).unwrap();
        assert_eq!(range, (1, 1, 11, 3));
        let text = |wb: &Workbook, r: i32, c: i32| wb.model.get_formatted_cell_value(0, r, c).unwrap();
        assert_eq!((text(&wb, 4, 1), text(&wb, 4, 3)), ("东 汇总".to_string(), "30".to_string()));
        assert_eq!(wb.model.get_cell_content(0, 8, 3).unwrap(), "=SUBTOTAL(9,C5:C7)");
        assert_eq!((text(&wb, 8, 3), text(&wb, 10, 3), text(&wb, 11, 1), text(&wb, 11, 3)), ("13".into(), "4".into(), "总计".into(), "47".into()));
        let o = wb.outline(0);
        assert_eq!((2..=11).map(|r| o.level(true, r)).collect::<Vec<_>>(), vec![2, 2, 1, 2, 2, 2, 1, 2, 1, 0]);
        wb.show_outline_level(0, true, 2).unwrap();
        assert_eq!((2..=11).filter(|&r| wb.model.get_model().is_row_hidden(0, r).unwrap()).collect::<Vec<_>>(), vec![2, 3, 5, 6, 7, 9]);
        // Replacing: a second run with another function swaps the rows instead of stacking them.
        let count = Subtotal { func: 3, label: "计数".into(), grand: "总计数".into(), ..spec.clone() };
        let range = wb.subtotal(0, range, &count).unwrap();
        assert_eq!(range, (1, 1, 11, 3));
        assert_eq!(text(&wb, 4, 3), "2");
        // A refused request (no column to total) leaves the old subtotals alone.
        let rows: Vec<String> = (1..=11).map(|r| text(&wb, r, 1)).collect();
        assert!(wb.subtotal(0, range, &Subtotal { cols: vec![], ..count.clone() }).is_err());
        assert_eq!((1..=11).map(|r| text(&wb, r, 1)).collect::<Vec<_>>(), rows);
        assert_eq!(text(&wb, 4, 3), "2");
        assert!((2..=11).all(|r| !wb.model.get_model().is_row_hidden(0, r).unwrap()));
        // Without replacing, a second field nests inside.
        let nested = Subtotal { by: 2, replace: false, ..spec.clone() };
        let wider = wb.subtotal(0, range, &nested).unwrap();
        assert_eq!(wider, (1, 1, 18, 3));
        let o = wb.outline(0);
        assert_eq!((2..=18).map(|r| o.level(true, r)).collect::<Vec<_>>(), vec![3, 2, 3, 2, 1, 3, 2, 3, 2, 3, 2, 1, 3, 2, 1, 0, 0]);
        assert_eq!((text(&wb, 6, 1), text(&wb, 17, 1), text(&wb, 18, 2), text(&wb, 18, 3)), ("东 计数".into(), "总计数".into(), "总计".into(), "47".into()));
        let back = wb.remove_subtotals(0, wider).unwrap();
        assert_eq!(back, (1, 1, 7, 3));
        assert!(wb.outline(0).rows.is_empty());
        assert_eq!((2..=7).map(|r| text(&wb, r, 3)).collect::<Vec<_>>(), vec!["10", "20", "5", "7", "1", "4"]);
        assert!(wb.remove_subtotals(0, back).is_err());
        assert!(wb.subtotal(0, (1, 1, 1, 3), &spec).is_err());
    }
}
