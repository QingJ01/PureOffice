//! 套用表格格式: tables (`xl/tables/tableN.xml` behind `<tableParts>`)
//! with their style, banding, header filter buttons and totals row, growing
//! with inserted rows / columns and with typing just below or beside them.
//! IronCalc reads tables only for structured references (and drops their
//! style), so the full model lives on [`Ext`](crate::ext::Ext); untouched
//! tables keep their parts verbatim.

use crate::{Workbook, autofilter::{AutoFilter, FilterCol}, calc, column_name, printing::Rect};
use pureoffice_opc::{Package, REL, Rel, next_rel_id, xml::{esc, parse}};
use std::collections::HashSet;

pub const TABLE_CT: &str = "application/vnd.openxmlformats-officedocument.spreadsheetml.table+xml";

#[derive(Clone, Debug, Default, PartialEq)]
pub struct TableColumn {
    pub id: u32,
    pub name: String,
    /// 汇总行: a label, or a function ("sum", "average", "count", "countNums", "max", "min", "stdDev", "var", "custom").
    pub totals_label: Option<String>,
    pub totals_fn: Option<String>,
    /// Attributes and children this model doesn't edit, verbatim.
    pub extra_attrs: String,
    pub extra: String,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Table {
    pub sheet: String,
    /// Workbook-unique `id` (0 = assigned on save).
    pub id: u32,
    /// `name` and `displayName`.
    pub name: String,
    /// Header, data and totals rows.
    pub range: Rect,
    pub header: bool,
    pub totals: bool,
    /// `tableStyleInfo` name ("TableStyleMedium2"); `None` = no style.
    pub style: Option<String>,
    pub first_col: bool,
    pub last_col: bool,
    pub row_stripes: bool,
    pub col_stripes: bool,
    /// 筛选按钮 and their criteria (range: header and data rows).
    pub filter: Option<AutoFilter>,
    pub columns: Vec<TableColumn>,
    /// The part it was read from.
    pub part: Option<String>,
    /// Root attributes, `sortState` and `extLst` this model doesn't edit.
    pub extra_attrs: String,
    pub sort_state: String,
    pub extra: String,
}

impl Table {
    /// The data rows (between header and totals).
    pub fn data_rows(&self) -> (i32, i32) { (self.range.0 + self.header as i32, self.range.2 - self.totals as i32) }
    pub fn contains(&self, r: i32, c: i32) -> bool { (self.range.0..=self.range.2).contains(&r) && (self.range.1..=self.range.3).contains(&c) }
    fn filter_range(&self) -> Rect { (self.range.0, self.range.1, self.range.2 - self.totals as i32, self.range.3) }
}

/// The 套用表格格式 gallery: style name, 中文, English.
pub const TABLE_STYLES: [(&str, &str, &str); 15] = [
    ("TableStyleLight1", "浅色 1", "Light 1"), ("TableStyleLight9", "浅色 9", "Light 9"), ("TableStyleLight15", "浅色 15", "Light 15"),
    ("TableStyleMedium2", "中等色 2", "Medium 2"), ("TableStyleMedium3", "中等色 3", "Medium 3"), ("TableStyleMedium4", "中等色 4", "Medium 4"),
    ("TableStyleMedium5", "中等色 5", "Medium 5"), ("TableStyleMedium6", "中等色 6", "Medium 6"), ("TableStyleMedium7", "中等色 7", "Medium 7"),
    ("TableStyleMedium9", "中等色 9", "Medium 9"), ("TableStyleMedium16", "中等色 16", "Medium 16"), ("TableStyleMedium23", "中等色 23", "Medium 23"),
    ("TableStyleDark1", "深色 1", "Dark 1"), ("TableStyleDark2", "深色 2", "Dark 2"), ("TableStyleDark9", "深色 9", "Dark 9"),
];

/// 表设计 options.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum TableFlag { Totals, RowStripes, ColStripes, FirstCol, LastCol, Filter }

/// How one cell of a table paints: fill, font, and the lines on its edges
/// (color, double).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TablePaint {
    pub fill: Option<u32>,
    pub bold: bool,
    pub color: Option<u32>,
    pub top: Option<(u32, bool)>,
    pub bottom: Option<(u32, bool)>,
}

fn flag(v: Option<&str>) -> bool { v.is_some_and(|v| v == "1" || v == "true") }
/// `f` with each absolute range on `sheet` over exactly rows `rows`, inside
/// columns `cols`, moved to rows `to` (`own` is the formula's own sheet).
fn follow_ranges(f: &str, own: &str, sheet: &str, cols: (i32, i32), rows: (i32, i32), to: (i32, i32)) -> Option<String> {
    let (mut out, mut i, mut quoted, mut changed) = (String::with_capacity(f.len()), 0, false, false);
    while let Some(ch) = f[i..].chars().next() {
        if ch == '"' { quoted = !quoted }
        if !quoted && ch == '$' && let Some((len, (r1, c1, r2, c2))) = abs_range(&f[i..]) {
            let on = sheet_before(&f[..i]).unwrap_or_else(|| own.to_string());
            if on == sheet && (r1, r2) == rows && c1 >= cols.0 && c2 <= cols.1 {
                out += &format!("${}${}:${}${}", column_name(c1), to.0, column_name(c2), to.1);
                (i, changed) = (i + len, true);
                continue;
            }
        }
        out.push(ch);
        i += ch.len_utf8();
    }
    changed.then_some(out)
}

/// `$B$2:$C$9` at the start of `s`: its length and (r1, c1, r2, c2).
fn abs_range(s: &str) -> Option<(usize, Rect)> {
    let b = s.as_bytes();
    let cell = |i: &mut usize| -> Option<(i32, i32)> {
        if b.get(*i) != Some(&b'$') { return None }
        let start = *i + 1;
        *i = start;
        while b.get(*i).is_some_and(u8::is_ascii_uppercase) { *i += 1 }
        let col = b[start..*i].iter().try_fold(0i32, |n, c| n.checked_mul(26)?.checked_add((c - b'A' + 1) as i32)).filter(|c| *c > 0)?;
        if b.get(*i) != Some(&b'$') { return None }
        let start = *i + 1;
        *i = start;
        while b.get(*i).is_some_and(u8::is_ascii_digit) { *i += 1 }
        Some((s[start..*i].parse().ok()?, col))
    };
    let mut i = 0;
    let (r1, c1) = cell(&mut i)?;
    if b.get(i) != Some(&b':') { return None }
    i += 1;
    let (r2, c2) = cell(&mut i)?;
    // Part of a longer name or reference: not this range.
    if b.get(i).is_some_and(|c| c.is_ascii_alphanumeric() || *c == b'_' || *c == b'$' || *c == b':') { return None }
    Some((i, (r1, c1, r2, c2)))
}

/// The sheet a reference names just before it (`Name!`, `'Na''me'!`).
fn sheet_before(head: &str) -> Option<String> {
    let head = head.strip_suffix('!')?;
    if let Some(q) = head.strip_suffix('\'') {
        let mut name = vec![];
        let mut chars = q.chars().rev().peekable();
        while let Some(c) = chars.next() {
            if c != '\'' { name.push(c); continue }
            if chars.peek() != Some(&'\'') { return Some(name.into_iter().rev().collect()) }
            chars.next();
            name.push('\'');
        }
        None
    } else {
        let name: Vec<char> = head.chars().rev().take_while(|c| c.is_alphanumeric() || *c == '_' || *c == '.').collect();
        (!name.is_empty()).then(|| name.into_iter().rev().collect())
    }
}

fn span_ref((r1, c1, r2, c2): Rect) -> String { format!("{}{r1}:{}{r2}", column_name(c1), column_name(c2)) }

/// Attributes not in `known`, as ` k="v"` text.
fn other_attrs(attrs: &[(String, String)], known: &[&str]) -> String {
    attrs.iter().filter(|(k, _)| !known.contains(&k.as_str()) && k != "xmlns").map(|(k, v)| format!(" {k}=\"{}\"", esc(v))).collect()
}

/// One table part.
pub(crate) fn parse_table(xml: &str, sheet: &str, part: &str) -> Option<Table> {
    let root = parse(xml)?;
    let range = crate::autofilter::ref_range(root.attr("ref")?)?;
    let inner = |n: &pureoffice_opc::xml::Node| { let s = &xml[n.span.0..n.span.1]; let open = s.find('>').map_or(s.len(), |i| i + 1); if s[..open].ends_with("/>") { String::new() } else { s[open..s.rfind("</").unwrap_or(s.len())].to_string() } };
    let columns = root.child("tableColumns").map(|cs| cs.children.iter().filter(|c| c.name == "tableColumn").map(|c| TableColumn {
        id: c.attr("id").and_then(|v| v.parse().ok()).unwrap_or(0),
        name: c.attr("name").unwrap_or_default().to_string(),
        totals_label: c.attr("totalsRowLabel").map(str::to_string),
        totals_fn: c.attr("totalsRowFunction").map(str::to_string),
        extra_attrs: other_attrs(&c.attrs, &["id", "name", "totalsRowLabel", "totalsRowFunction"]),
        extra: inner(c),
    }).collect()).unwrap_or_default();
    let info = root.child("tableStyleInfo");
    let piece = |name: &str| root.child(name).map(|n| xml[n.span.0..n.span.1].to_string()).unwrap_or_default();
    Some(Table {
        sheet: sheet.to_string(),
        id: root.attr("id").and_then(|v| v.parse().ok()).unwrap_or(0),
        name: root.attr("name").or(root.attr("displayName")).unwrap_or_default().to_string(),
        range,
        header: root.attr("headerRowCount").is_none_or(|v| v != "0"),
        totals: root.attr("totalsRowCount").is_some_and(|v| v != "0"),
        style: info.and_then(|i| i.attr("name")).map(str::to_string),
        first_col: flag(info.and_then(|i| i.attr("showFirstColumn"))),
        last_col: flag(info.and_then(|i| i.attr("showLastColumn"))),
        row_stripes: flag(info.and_then(|i| i.attr("showRowStripes"))),
        col_stripes: flag(info.and_then(|i| i.attr("showColumnStripes"))),
        filter: root.child("autoFilter").and_then(|_| crate::autofilter::parse(xml)),
        columns,
        part: Some(part.to_string()),
        extra_attrs: other_attrs(&root.attrs, &["id", "name", "displayName", "ref", "headerRowCount", "totalsRowCount", "totalsRowShown"]),
        sort_state: piece("sortState"),
        extra: piece("extLst"),
    })
}

/// A table's part XML.
pub(crate) fn table_xml(t: &Table, id: u32) -> String {
    let mut s = format!("<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n<table xmlns=\"http://schemas.openxmlformats.org/spreadsheetml/2006/main\" id=\"{id}\" name=\"{n}\" displayName=\"{n}\" ref=\"{}\"", span_ref(t.range), n = esc(&t.name));
    if !t.header { s += " headerRowCount=\"0\""; }
    s += if t.totals { " totalsRowCount=\"1\"" } else { " totalsRowShown=\"0\"" };
    s += &t.extra_attrs;
    s += ">";
    if let Some(f) = &t.filter { s += &crate::autofilter::to_xml(&AutoFilter { range: t.filter_range(), cols: f.cols.clone() }).unwrap_or_else(|| format!("<autoFilter ref=\"{}\"/>", span_ref(t.filter_range()))); }
    s += &t.sort_state;
    s += &format!("<tableColumns count=\"{}\">", t.columns.len());
    for c in &t.columns {
        s += &format!("<tableColumn id=\"{}\" name=\"{}\"", c.id, esc(&c.name));
        if let Some(l) = &c.totals_label { s += &format!(" totalsRowLabel=\"{}\"", esc(l)); }
        if let Some(f) = &c.totals_fn { s += &format!(" totalsRowFunction=\"{}\"", esc(f)); }
        s += &c.extra_attrs;
        s += &if c.extra.is_empty() { "/>".to_string() } else { format!(">{}</tableColumn>", c.extra) };
    }
    s += "</tableColumns>";
    if let Some(style) = &t.style {
        s += &format!("<tableStyleInfo name=\"{}\" showFirstColumn=\"{}\" showLastColumn=\"{}\" showRowStripes=\"{}\" showColumnStripes=\"{}\"/>", esc(style), t.first_col as u8, t.last_col as u8, t.row_stripes as u8, t.col_stripes as u8);
    }
    s += &t.extra;
    s + "</table>"
}

/// Reading: the tables behind every sheet's `tableParts`.
pub(crate) fn read(pkg: &Package, x: &mut crate::ext::Ext) {
    let Some(main) = pkg.main_part() else { return };
    for (name, part) in crate::preserve::sheet_parts(pkg, &main) {
        for rel in pkg.rels(&part).into_iter().filter(|r| r.short_kind() == "table" && !r.external) {
            if let Some(t) = pkg.text(&rel.target).and_then(|xml| parse_table(&xml, &name, &rel.target)) { x.tables.push(t); }
        }
    }
}

/// Saving: sheets whose tables changed get their parts, relationships and
/// `tableParts` rewritten; the others keep what the merge copied.
pub(crate) fn apply(pkg: &mut Package, wb: &Workbook) {
    let Some(main) = pkg.main_part() else { return };
    // Header cells name the columns (unique, never empty).
    let now: Vec<Table> = wb.x.tables.iter().map(|t| { let mut t = t.clone(); wb.sync_names(&mut t); t }).collect();
    if now == wb.x_orig.tables { return }
    let mut ids: HashSet<u32> = now.iter().map(|t| t.id).filter(|i| *i > 0).collect();
    let mut seen = HashSet::new();
    let mut next_id = || { let mut i = 1; while ids.contains(&i) { i += 1; } ids.insert(i); i };
    let mut taken: HashSet<String> = pkg.parts.iter().map(|p| p.0.clone()).collect();
    for (name, part) in crate::preserve::sheet_parts(pkg, &main) {
        let mine: Vec<&Table> = now.iter().filter(|t| t.sheet == name).collect();
        let was: Vec<&Table> = wb.x_orig.tables.iter().filter(|t| t.sheet == name).collect();
        let rels = pkg.rels(&part);
        let old: Vec<Rel> = rels.iter().filter(|r| r.short_kind() == "table" && !r.external).cloned().collect();
        if mine == was && old.len() == mine.len() { continue }
        let mut new_rels: Vec<Rel> = rels.iter().filter(|r| !(r.short_kind() == "table" && !r.external)).cloned().collect();
        let mut refs = vec![];
        for t in mine {
            let keep = t.part.clone().filter(|p| old.iter().any(|r| r.target == *p) && seen.insert(p.clone()));
            let target = keep.clone().unwrap_or_else(|| { let mut n = 1; while taken.contains(&format!("xl/tables/table{n}.xml")) { n += 1; } let p = format!("xl/tables/table{n}.xml"); taken.insert(p.clone()); p });
            let unchanged = keep.is_some() && was.contains(&t);
            if !unchanged { let id = if t.id > 0 && keep.is_some() { t.id } else { next_id() }; pkg.put(&target, table_xml(t, id), Some(TABLE_CT)); }
            let id = old.iter().find(|r| r.target == target).map(|r| r.id.clone()).unwrap_or_else(|| next_rel_id(&new_rels.iter().chain(&old).cloned().collect::<Vec<_>>()));
            new_rels.push(Rel { id: id.clone(), kind: format!("{REL}/table"), target, external: false });
            refs.push(id);
        }
        for r in &old { if !new_rels.iter().any(|n| n.target == r.target) { pkg.remove(&r.target); } }
        pkg.set_rels(&part, &new_rels);
        let Some(xml) = pkg.text(&part) else { continue };
        let el = (!refs.is_empty()).then(|| format!("<tableParts count=\"{}\">{}</tableParts>", refs.len(), refs.iter().map(|r| format!("<tablePart r:id=\"{r}\"/>")).collect::<String>()));
        pkg.put(&part, crate::preserve::set_child(&xml, "tableParts", crate::preserve::SHEET_ORDER, el.as_deref()), None);
    }
}

/// `col id`s ≥ `from` move by `n` (columns inserted / deleted inside a filter).
fn shift_filter_cols(f: &mut AutoFilter, from: u32, n: i32) {
    let gone = |c: u32| n < 0 && c >= from && c < from + n.unsigned_abs();
    let moved = |c: u32| if c >= from { (c as i32 + n).max(0) as u32 } else { c };
    f.cols = f.cols.drain(..).filter(|fc| !gone(fc.col())).map(|fc| match fc {
        FilterCol::Values { col, values } => FilterCol::Values { col: moved(col), values },
        FilterCol::Custom { col, op, val } => FilterCol::Custom { col: moved(col), op, val },
        FilterCol::Top10 { col, val, top, percent } => FilterCol::Top10 { col: moved(col), val, top, percent },
        FilterCol::Dynamic { col, kind } => FilterCol::Dynamic { col: moved(col), kind },
        FilterCol::Color { col, dxf_id, by_fill, rgb } => FilterCol::Color { col: moved(col), dxf_id, by_fill, rgb },
        FilterCol::Raw(s) => { let c = FilterCol::Raw(s.clone()).col(); FilterCol::Raw(s.replacen(&format!("colId=\"{c}\""), &format!("colId=\"{}\"", moved(c)), 1)) }
    }).collect();
}

/// The palette of a built-in style: (header fill, header text, body fill,
/// stripe fill, line color, line kind) where the kind is 0 none, 1 header and
/// table edges, 2 every row. Colors are theme slots with tints.
type Slot = (i32, f64);
struct Palette { header: Option<Slot>, header_text: Option<Slot>, body: Option<Slot>, stripe: Option<Slot>, text: Option<Slot>, line: Slot, lines: u8 }

fn palette(style: &str) -> Option<Palette> {
    let (family, n) = ["Light", "Medium", "Dark"].iter().find_map(|f| style.strip_prefix("TableStyle")?.strip_prefix(f)?.parse::<i32>().ok().map(|n| (*f, n)))?;
    let k = (n - 1) % 7;
    // Slot 1 is dark 1 (black), 4 … 9 the accents (IronCalc's theme order).
    let accent = |tint: f64| -> Slot { if k == 0 { (1, if tint > 0. { tint.min(0.85) } else { tint }) } else { (3 + k, tint) } };
    let white = Some((0, 0.));
    let black = (1, 0.);
    Some(match (family, (n - 1) / 7) {
        ("Light", 0) => Palette { header: None, header_text: None, body: None, stripe: Some(accent(0.8)), text: None, line: accent(0.), lines: 1 },
        ("Light", 1) => Palette { header: Some(accent(0.)), header_text: white, body: None, stripe: None, text: None, line: accent(0.), lines: 1 },
        ("Light", _) => Palette { header: None, header_text: None, body: None, stripe: Some(accent(0.8)), text: None, line: accent(0.4), lines: 2 },
        ("Medium", 0) => Palette { header: Some(accent(0.)), header_text: white, body: None, stripe: Some(accent(0.8)), text: None, line: accent(0.4), lines: 2 },
        ("Medium", 1) => Palette { header: Some(accent(0.)), header_text: white, body: Some(accent(0.8)), stripe: Some(accent(0.6)), text: None, line: (0, 0.), lines: 2 },
        ("Medium", 2) => Palette { header: Some(black), header_text: white, body: None, stripe: Some(accent(0.8)), text: None, line: black, lines: 1 },
        ("Medium", _) => Palette { header: Some(accent(0.6)), header_text: None, body: Some(accent(0.8)), stripe: Some(accent(0.6)), text: None, line: accent(0.), lines: 1 },
        ("Dark", 0) => Palette { header: Some(black), header_text: white, body: Some(accent(-0.25)), stripe: Some(accent(-0.5)), text: white, line: black, lines: 1 },
        _ => Palette { header: Some(black), header_text: white, body: Some(accent(0.6)), stripe: Some(accent(0.4)), text: None, line: black, lines: 1 },
    })
}

fn unique(name: &str, taken: &[String]) -> String {
    let mut out = name.to_string();
    let mut i = 2;
    while taken.iter().any(|t| t.eq_ignore_ascii_case(&out)) { out = format!("{name}{i}"); i += 1; }
    out
}

fn overlaps(a: Rect, b: Rect) -> bool { a.0.max(b.0) <= a.2.min(b.2) && a.1.max(b.1) <= a.3.min(b.3) }

impl Workbook {
    /// The tables of a sheet with their indices in `x.tables`.
    pub fn tables_on(&self, sheet: u32) -> Vec<(usize, &Table)> {
        let Some(name) = self.sheet_name(sheet) else { return vec![] };
        self.x.tables.iter().enumerate().filter(|(_, t)| t.sheet == name).collect()
    }
    pub fn table_at(&self, sheet: u32, r: i32, c: i32) -> Option<usize> { self.tables_on(sheet).into_iter().find(|(_, t)| t.contains(r, c)).map(|(i, _)| i) }

    /// Column names from the header cells: never empty, never repeated.
    pub(crate) fn sync_names(&self, t: &mut Table) {
        if !t.header { return }
        let Some(sheet) = self.sheet_names().iter().position(|n| *n == t.sheet) else { return };
        let mut taken: Vec<String> = vec![];
        for (i, c) in (t.range.1..=t.range.3).enumerate() {
            let text = self.model.get_formatted_cell_value(sheet as u32, t.range.0, c).unwrap_or_default();
            let base = if text.trim().is_empty() { format!("Column{}", i + 1) } else { text };
            let name = unique(&base, &taken);
            taken.push(name.clone());
            if let Some(col) = t.columns.get_mut(i) { col.name = name; } else { t.columns.push(TableColumn { id: i as u32 + 1, name, ..Default::default() }); }
        }
        t.columns.truncate((t.range.3 - t.range.1 + 1) as usize);
    }

    fn table_names(&self) -> Vec<String> {
        self.x.tables.iter().map(|t| t.name.clone()).chain(self.defined_names().into_iter().map(|d| d.0)).collect()
    }

    /// Hands the tables to IronCalc so `Table1[Column]` in formulas typed
    /// from now on resolves against their current ranges and header names.
    /// `gone` names tables just removed; IronCalc's other tables (ones this
    /// model couldn't read) are kept.
    pub(crate) fn sync_calc_tables(&mut self, gone: &[String]) {
        let mut all = self.model.get_tables().clone();
        let mine: Vec<calc::types::Table> = self.x.tables.iter().map(|t| {
            let mut t = t.clone();
            self.sync_names(&mut t);
            calc::types::Table {
                name: t.name.clone(), display_name: t.name.clone(), sheet_name: t.sheet.clone(), reference: span_ref(t.range),
                totals_row_count: t.totals as u32, header_row_count: t.header as u32,
                header_row_dxf_id: None, data_dxf_id: None, totals_row_dxf_id: None,
                columns: t.columns.iter().map(|c| calc::types::TableColumn { id: c.id, name: c.name.clone(), totals_row_label: c.totals_label.clone(), totals_row_function: c.totals_fn.clone(), ..Default::default() }).collect(),
                style_info: calc::types::TableStyleInfo { name: t.style.clone(), show_first_column: t.first_col, show_last_column: t.last_col, show_row_stripes: t.row_stripes, show_column_stripes: t.col_stripes },
                has_filters: t.filter.is_some(),
            }
        }).collect();
        all.retain(|k, _| !gone.iter().chain(mine.iter().map(|t| &t.name)).any(|n| n.eq_ignore_ascii_case(k)));
        all.extend(mine.into_iter().map(|t| (t.name.clone(), t)));
        if all != *self.model.get_tables() { self.model.set_tables(all); }
    }

    /// 套用表格格式 / 插入表格: `range` becomes a table. Without a header
    /// row one is added above (`col` names it: "列1" …).
    pub fn create_table(&mut self, sheet: u32, range: Rect, header: bool, style: &str, prefix: &str, col: &str) -> Result<usize, String> {
        let name = self.sheet_name(sheet).ok_or("no sheet")?;
        let (mut r1, c1, mut r2, c2) = range;
        if r2 < r1 || c2 < c1 || c2 - c1 > 16383 { return Err("无效的区域 / Invalid range".into()) }
        if self.x.tables.iter().any(|t| t.sheet == name && overlaps(t.range, range)) { return Err("表不能与其他表重叠 / Tables can't overlap".into()) }
        if self.model.get_merged_cells(sheet).unwrap_or_default().iter().any(|m| overlaps((m.row, m.column, m.last_row(), m.last_column()), range)) { return Err("表中不能有合并单元格 / A table can't contain merged cells".into()) }
        if !header {
            let free = r1 > 1 && (c1..=c2).all(|c| self.model.get_cell_content(sheet, r1 - 1, c).unwrap_or_default().is_empty());
            if free { r1 -= 1; } else { self.insert_rows_at(sheet, r1, 1)?; r2 += 1; }
            for (i, c) in (c1..=c2).enumerate() { self.model.set_user_input(sheet, r1, c, &format!("{col}{}", i + 1))?; }
        }
        if r2 == r1 { r2 += 1; }
        // A sheet filter over the same cells gives way to the table's own.
        if self.filters.get(&name).is_some_and(|f| overlaps(f.range, (r1, c1, r2, c2))) { self.filters.remove(&name); }
        let names = self.table_names();
        let tname = (1..).map(|i| format!("{prefix}{i}")).find(|n| !names.iter().any(|t| t.eq_ignore_ascii_case(n))).unwrap_or_default();
        let mut t = Table { sheet: name, name: tname, range: (r1, c1, r2, c2), header: true, style: Some(style.to_string()), row_stripes: true, filter: Some(AutoFilter { range: (r1, c1, r2, c2), cols: vec![] }), ..Default::default() };
        self.sync_names(&mut t);
        self.x.tables.push(t);
        self.sync_calc_tables(&[]);
        self.auto_evaluate();
        Ok(self.x.tables.len() - 1)
    }

    pub fn set_table_style(&mut self, i: usize, style: Option<&str>) { if let Some(t) = self.x.tables.get_mut(i) { t.style = style.map(str::to_string); } }

    /// 表设计 check boxes. 汇总行 adds (or clears) a row: a label under the
    /// first column and SUBTOTAL(109) under the last.
    pub fn set_table_flag(&mut self, i: usize, flag: TableFlag, on: bool, label: &str) -> Result<(), String> {
        let t = self.x.tables.get(i).ok_or("no table")?.clone();
        let sheet = self.sheet_names().iter().position(|n| *n == t.sheet).ok_or("no sheet")? as u32;
        let mut t = t;
        match flag {
            TableFlag::Totals if on != t.totals => {
                let (r1, c1, r2, c2) = t.range;
                if on {
                    let below = r2 + 1;
                    if (c1..=c2).any(|c| !self.model.get_cell_content(sheet, below, c).unwrap_or_default().is_empty()) { self.insert_rows_at(sheet, below, 1)?; }
                    self.model.set_user_input(sheet, below, c1, label)?;
                    if c2 > c1 || !t.header {
                        let n = column_name(c2);
                        self.model.set_user_input(sheet, below, c2, &format!("=SUBTOTAL(109,{n}{}:{n}{r2})", r1 + t.header as i32))?;
                    }
                    t = self.x.tables[i].clone();
                    t.range.2 = below;
                    t.totals = true;
                    if let Some(c) = t.columns.first_mut() { c.totals_label = Some(label.to_string()); c.totals_fn = None; }
                    if c2 > c1 && let Some(c) = t.columns.last_mut() { c.totals_fn = Some("sum".into()); c.totals_label = None; }
                } else {
                    self.model.range_clear_contents(&calc::expressions::types::Area { sheet, row: r2, column: c1, width: c2 - c1 + 1, height: 1 })?;
                    t.range.2 -= 1;
                    t.totals = false;
                    for c in &mut t.columns { c.totals_fn = None; c.totals_label = None; }
                }
            }
            TableFlag::Totals => {}
            TableFlag::RowStripes => t.row_stripes = on,
            TableFlag::ColStripes => t.col_stripes = on,
            TableFlag::FirstCol => t.first_col = on,
            TableFlag::LastCol => t.last_col = on,
            TableFlag::Filter => {
                if !on && t.filter.as_ref().is_some_and(|f| !f.cols.is_empty()) { let (a, b) = t.data_rows(); if b >= a { self.model.set_rows_hidden(sheet, a, b, false)?; } }
                t.filter = on.then(|| AutoFilter { range: t.filter_range(), cols: vec![] });
            }
        }
        let fr = t.filter_range();
        if let Some(f) = &mut t.filter { f.range = fr; }
        self.x.tables[i] = t;
        self.sync_calc_tables(&[]);
        // Manual calculation keeps its cached results until F9.
        self.auto_evaluate();
        Ok(())
    }

    /// 调整表格大小: same header row, at least one data row, no overlap.
    pub fn resize_table(&mut self, i: usize, range: Rect) -> Result<(), String> {
        let t = self.x.tables.get(i).ok_or("no table")?;
        if range.0 != t.range.0 || range.2 <= range.0 || range.3 < range.1 { return Err("标题行必须保持不变，且至少有一行数据 / Keep the header row and at least one data row".into()) }
        if self.x.tables.iter().enumerate().any(|(j, o)| j != i && o.sheet == t.sheet && overlaps(o.range, range)) { return Err("表不能与其他表重叠 / Tables can't overlap".into()) }
        let mut t = t.clone();
        let old = t.clone();
        let old_c1 = t.range.1;
        t.range = range;
        if old_c1 != range.1 { t.columns.clear(); }
        let fr = t.filter_range();
        if let Some(f) = &mut t.filter { f.range = fr; if old_c1 != range.1 { f.cols.clear(); } }
        self.sync_names(&mut t);
        self.x.tables[i] = t.clone();
        self.follow_table_rows(&old, &t);
        self.sync_calc_tables(&[]);
        Ok(())
    }

    /// 转换为区域: the table goes; its look stays as cell formatting.
    pub fn convert_table_to_range(&mut self, i: usize) -> Result<(), String> {
        let t = self.x.tables.get(i).ok_or("no table")?.clone();
        let sheet = self.sheet_names().iter().position(|n| *n == t.sheet).ok_or("no sheet")? as u32;
        let (r1, c1, r2, c2) = t.range;
        for r in r1..=r2 {
            for c in c1..=c2 {
                let Some(p) = self.table_paint(sheet, r, c) else { continue };
                let area = calc::expressions::types::Area { sheet, row: r, column: c, width: 1, height: 1 };
                let own = self.model.get_cell_style(sheet, r, c)?;
                if let Some(f) = p.fill && own.fill.color == calc::types::Color::None { self.model.update_range_style(&area, "fill.bg_color", &format!("#{f:06X}"))?; }
                if p.bold { self.model.update_range_style(&area, "font.b", "true")?; }
                if let Some(f) = p.color { self.model.update_range_style(&area, "font.color", &format!("#{f:06X}"))?; }
                for (edge, line) in [("Bottom", p.bottom), ("Top", p.top)] {
                    let Some((col, double)) = line else { continue };
                    let item = serde_json::json!({ "style": if double { "double" } else { "thin" }, "color": format!("#{col:06X}") });
                    let ba: calc::BorderArea = serde_json::from_value(serde_json::json!({ "item": item, "type": edge })).map_err(|e| e.to_string())?;
                    self.model.set_area_with_border(&area, &ba)?;
                }
            }
        }
        if t.filter.as_ref().is_some_and(|f| !f.cols.is_empty()) { let (a, b) = t.data_rows(); if b >= a { self.model.set_rows_hidden(sheet, a, b, false)?; } }
        self.x.tables.remove(i);
        self.drop_orphan_slicers();
        self.sync_calc_tables(&[t.name]);
        Ok(())
    }

    /// Typing just below a table (without a totals row) or just right of
    /// it makes it grow, like the spreadsheet apps' auto-expansion.
    /// Also refreshes IronCalc's copy, since a header cell may have changed.
    pub fn grow_table_for(&mut self, sheet: u32, r: i32, c: i32) -> bool {
        let before = if self.x.tables.is_empty() { vec![] } else { self.x.tables.clone() };
        let grew = self.grow_table(sheet, r, c);
        if grew { for (old, new) in before.iter().zip(self.x.tables.clone()) { if old.name == new.name { self.follow_table_rows(old, &new); } } }
        if !self.x.tables.is_empty() { self.sync_calc_tables(&[]); }
        grew
    }

    fn grow_table(&mut self, sheet: u32, r: i32, c: i32) -> bool {
        if self.model.get_cell_content(sheet, r, c).unwrap_or_default().is_empty() { return false }
        let Some(name) = self.sheet_name(sheet) else { return false };
        let Some(i) = self.x.tables.iter().position(|t| t.sheet == name && ((r == t.range.2 + 1 && !t.totals && (t.range.1..=t.range.3).contains(&c)) || (c == t.range.3 + 1 && (t.range.0..=t.range.2).contains(&r)))) else { return false };
        let mut range = self.x.tables[i].range;
        if r == range.2 + 1 { range.2 += 1 } else { range.3 += 1 }
        if self.x.tables.iter().enumerate().any(|(j, o)| j != i && o.sheet == name && overlaps(o.range, range)) { return false }
        let t = &mut self.x.tables[i];
        t.range = range;
        if let Some(f) = &mut t.filter { f.range = (range.0, range.1, range.2 - t.totals as i32, range.3); }
        let mut t = t.clone();
        self.sync_names(&mut t);
        self.x.tables[i] = t;
        true
    }

    /// Rows / columns inserted or deleted on `sheet`: tables move, grow and shrink.
    pub(crate) fn tables_shift(&mut self, sheet: u32, rows: bool, at: i32, n: i32) {
        let Some(name) = self.sheet_name(sheet) else { return };
        let mut gone = vec![];
        for (i, t) in self.x.tables.iter_mut().enumerate().filter(|(_, t)| t.sheet == name) {
            let (a, b) = if rows { (t.range.0, t.range.2) } else { (t.range.1, t.range.3) };
            let (na, nb) = if n > 0 {
                if at <= a { (a + n, b + n) } else if at <= b { (a, b + n) } else { (a, b) }
            } else {
                let (d1, d2) = (at, at - n - 1);
                if d1 <= a && d2 >= b { gone.push(i); continue }
                if rows && t.header && (d1..=d2).contains(&a) { gone.push(i); continue }
                (if a > d2 { a + n } else if a >= d1 { d1 } else { a }, if b > d2 { b + n } else if b >= d1 { d1 - 1 } else { b })
            };
            let nb = nb.max(na);
            if !rows {
                if n > 0 && at > a && at <= b {
                    let from = (at - a) as usize;
                    for k in 0..n as usize { t.columns.insert((from + k).min(t.columns.len()), TableColumn::default()); }
                    if let Some(f) = &mut t.filter { shift_filter_cols(f, from as u32, n); }
                } else if n < 0 {
                    let (d1, d2) = (at.max(a), (at - n - 1).min(b));
                    if d1 <= d2 {
                        let (s, e) = ((d1 - a) as usize, (d2 - a) as usize);
                        if s < t.columns.len() { t.columns.drain(s..=e.min(t.columns.len() - 1)); }
                        if let Some(f) = &mut t.filter { shift_filter_cols(f, s as u32, -(d2 - d1 + 1)); }
                    }
                }
                let mut next = t.columns.iter().map(|c| c.id).max().unwrap_or(0);
                for c in t.columns.iter_mut().filter(|c| c.id == 0) { next += 1; c.id = next; }
            }
            if rows { t.range.0 = na; t.range.2 = nb; } else { t.range.1 = na; t.range.3 = nb; }
            let fr = t.filter_range();
            if let Some(f) = &mut t.filter { f.range = fr; }
        }
        let gone: Vec<String> = gone.into_iter().rev().map(|i| self.x.tables.remove(i).name).collect();
        let mine: Vec<usize> = self.x.tables.iter().enumerate().filter(|(_, t)| t.sheet == name && t.header).map(|(i, _)| i).collect();
        for i in mine { let mut t = self.x.tables[i].clone(); self.sync_names(&mut t); self.x.tables[i] = t; }
        self.drop_orphan_slicers();
        if !gone.is_empty() || self.x.tables.iter().any(|t| t.sheet == name) { self.sync_calc_tables(&gone); }
    }

    /// Formulas read a table's columns as `Table1[金额]` parsed: an absolute
    /// range over exactly its data rows (IronCalc keeps the range, not the
    /// name). When the table grows or shrinks those ranges follow it, so a
    /// total takes in the added records.
    fn follow_table_rows(&mut self, old: &Table, new: &Table) {
        let ((oa, ob), (na, nb)) = (old.data_rows(), new.data_rows());
        // Columns that moved (another first column) have no mapping.
        if old.sheet != new.sheet || old.range.1 != new.range.1 || (oa, ob) == (na, nb) || ob < oa || nb < na { return }
        let names = self.sheet_names();
        let mut edits = vec![];
        for (si, ws) in self.model.get_model().workbook.worksheets.iter().enumerate() {
            let Some(own) = names.get(si) else { continue };
            for (r, c, cell) in ws.sheet_data.cells() {
                if !matches!(*cell, calc::types::Cell::CellFormula { .. }) { continue }
                let Ok(f) = self.model.get_cell_content(si as u32, r, c) else { continue };
                if let Some(g) = follow_ranges(&f, own, &new.sheet, (old.range.1, old.range.3), (oa, ob), (na, nb)) { edits.push((si as u32, r, c, g)); }
            }
        }
        for (s, r, c, f) in edits { let _ = self.model.set_user_input(s, r, c, &f); }
    }

    /// How a table cell paints under its style, if it sits in a table.
    pub fn table_paint(&self, sheet: u32, r: i32, c: i32) -> Option<TablePaint> {
        let name = self.sheet_name(sheet)?;
        let t = self.x.tables.iter().find(|t| t.sheet == name && t.contains(r, c))?;
        let p = palette(t.style.as_deref()?)?;
        let color = |s: Slot| u32::from_str_radix(self.model.resolve_color(&calc::types::Color::Theme(s.0, s.1)).trim_start_matches('#'), 16).ok();
        let (r1, c1, r2, c2) = t.range;
        let header = t.header && r == r1;
        let totals = t.totals && r == r2;
        let mut out = TablePaint::default();
        let line = color(p.line);
        if header {
            out.fill = p.header.and_then(color);
            out.color = p.header_text.and_then(color);
            out.bold = true;
            if p.lines > 0 && p.header.is_none() { out.bottom = line.map(|l| (l, false)); out.top = line.map(|l| (l, false)); }
        } else if totals {
            out.bold = true;
            out.top = line.map(|l| (l, true));
            if p.lines > 0 { out.bottom = line.map(|l| (l, false)); }
            if p.body.is_some() && p.text.is_some() { out.fill = p.header.and_then(color); out.color = p.header_text.and_then(color); }
        } else {
            let i = r - (r1 + t.header as i32);
            let j = c - c1;
            let stripe = (t.row_stripes && i % 2 == 0) || (t.col_stripes && j % 2 == 0);
            out.fill = if stripe { p.stripe.or(p.body) } else { p.body }.and_then(color);
            out.color = p.text.and_then(color);
            if p.lines == 2 { out.bottom = line.map(|l| (l, false)); }
            if p.lines == 1 && r == r2 { out.bottom = line.map(|l| (l, false)); }
            out.bold = (t.first_col && c == c1) || (t.last_col && c == c2);
        }
        Some(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pureoffice_opc::FileKind;
    use crate::history::WorkbookHistory;

    fn data() -> Workbook {
        let mut wb = Workbook::new("tables");
        let rows = [["地区", "产品", "金额"], ["东", "甲", "10"], ["东", "乙", "20"], ["西", "甲", "5"]];
        wb.fill(0, &rows.iter().map(|r| r.iter().map(|s| s.to_string()).collect()).collect::<Vec<_>>()).unwrap();
        wb
    }

    #[test]
    fn tables_round_trip_with_style_totals_filter_and_new_parts() {
        let mut wb = data();
        let i = wb.create_table(0, (1, 1, 4, 3), true, "TableStyleMedium9", "表", "列").unwrap();
        assert_eq!(wb.x.tables[i].name, "表1");
        assert_eq!(wb.x.tables[i].columns.iter().map(|c| c.name.as_str()).collect::<Vec<_>>(), ["地区", "产品", "金额"]);
        wb.set_table_flag(i, TableFlag::Totals, true, "汇总").unwrap();
        assert_eq!(wb.x.tables[i].range, (1, 1, 5, 3));
        assert_eq!(wb.model.get_formatted_cell_value(0, 5, 3).unwrap(), "35");
        wb.set_table_flag(i, TableFlag::FirstCol, true, "").unwrap();
        wb.filter_table = Some("表1".into());
        wb.model.set_selected_cell(2, 1).unwrap();
        wb.filter_values(1, Some(["东".to_string()].into_iter().collect())).unwrap();
        assert!(wb.model.get_model().is_row_hidden(0, 4).unwrap() && !wb.model.get_model().is_row_hidden(0, 5).unwrap());
        assert!(wb.auto_filter(0).is_none());
        let j = wb.create_table(0, (8, 1, 9, 2), false, "TableStyleLight1", "表", "列").unwrap();
        assert_eq!(wb.x.tables[j].range, (7, 1, 9, 2));
        assert_eq!(wb.model.get_formatted_cell_value(0, 7, 2).unwrap(), "列2");
        assert!(wb.create_table(0, (2, 2, 3, 3), true, "TableStyleLight1", "表", "列").is_err());
        let bytes = wb.save(FileKind::Xlsx).unwrap();
        let pkg = Package::read(&bytes).unwrap();
        let sheet = pkg.text("xl/worksheets/sheet1.xml").unwrap();
        assert!(sheet.contains("<tableParts count=\"2\">"), "{sheet}");
        let t1 = pkg.text("xl/tables/table1.xml").unwrap();
        for needle in ["ref=\"A1:C5\"", "totalsRowCount=\"1\"", "<autoFilter ref=\"A1:C4\">", "<filter val=\"东\"/>", "totalsRowLabel=\"汇总\"", "totalsRowFunction=\"sum\"", "name=\"TableStyleMedium9\" showFirstColumn=\"1\""] { assert!(t1.contains(needle), "{needle}: {t1}"); }
        assert_eq!(pkg.content_type("xl/tables/table2.xml"), Some(TABLE_CT));
        let mut back = Workbook::open(&bytes, FileKind::Xlsx, "tables").unwrap();
        let mut want = wb.x.tables.clone();
        for (k, t) in want.iter_mut().enumerate() { t.part = Some(format!("xl/tables/table{}.xml", k + 1)); t.id = k as u32 + 1; for (n, c) in t.columns.iter_mut().enumerate() { c.id = n as u32 + 1; } }
        assert_eq!(back.x.tables, want);
        // Untouched tables stay byte-for-byte; a style change rewrites only that part.
        let again = Package::read(&back.save(FileKind::Xlsx).unwrap()).unwrap();
        assert_eq!(again.text("xl/tables/table1.xml"), pkg.text("xl/tables/table1.xml"));
        back.set_table_style(1, Some("TableStyleDark2"));
        let third = Package::read(&back.save(FileKind::Xlsx).unwrap()).unwrap();
        assert_eq!(third.text("xl/tables/table1.xml"), pkg.text("xl/tables/table1.xml"));
        assert!(third.text("xl/tables/table2.xml").unwrap().contains("TableStyleDark2"));
        // Converting the last one to a range removes its part and relationship.
        back.convert_table_to_range(1).unwrap();
        let fourth = Package::read(&back.save(FileKind::Xlsx).unwrap()).unwrap();
        assert!(!fourth.has("xl/tables/table2.xml") && fourth.text("xl/worksheets/sheet1.xml").unwrap().contains("<tableParts count=\"1\">"));
        assert!(back.compatibility_report(FileKind::Xls).issues.iter().any(|i| i.code == "sheet.tables"));
    }

    #[test]
    fn foreign_table_pieces_survive_an_edit_and_cell_styles_round_trip() {
        let xml = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<table xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" xmlns:xr="http://schemas.microsoft.com/office/spreadsheetml/2014/revision" id="3" name="Sales" displayName="Sales" ref="A1:B4" totalsRowShown="0" headerRowDxfId="2" xr:uid="{1}"><autoFilter ref="A1:B4"/><sortState ref="A2:B4"><sortCondition ref="A2:A4"/></sortState><tableColumns count="2"><tableColumn id="1" name="地区"/><tableColumn id="2" name="金额" dataDxfId="1"><calculatedColumnFormula>[@金额]*2</calculatedColumnFormula></tableColumn></tableColumns><tableStyleInfo name="TableStyleLight9" showFirstColumn="0" showLastColumn="0" showRowStripes="1" showColumnStripes="0"/><extLst><ext uri="{x}"/></extLst></table>"#;
        let t = parse_table(xml, "Sheet1", "xl/tables/table3.xml").unwrap();
        assert_eq!((t.id, t.name.as_str(), t.range, t.style.as_deref(), t.row_stripes), (3, "Sales", (1, 1, 4, 2), Some("TableStyleLight9"), true));
        let mut changed = t.clone();
        changed.col_stripes = true;
        let out = table_xml(&changed, 3);
        for piece in ["headerRowDxfId=\"2\"", "xr:uid=\"{1}\"", "<sortState ref=\"A2:B4\"><sortCondition ref=\"A2:A4\"/></sortState>", "dataDxfId=\"1\"><calculatedColumnFormula>[@金额]*2</calculatedColumnFormula></tableColumn>", "showColumnStripes=\"1\"", "<extLst><ext uri=\"{x}\"/></extLst></table>"] { assert!(out.contains(piece), "{piece}: {out}"); }
        assert_eq!(parse_table(&out, "Sheet1", "xl/tables/table3.xml").unwrap(), changed);
        // 单元格样式: the named style and its look come back from the file.
        let mut wb = data();
        wb.model.set_selected_cell(2, 3).unwrap();
        wb.model.on_apply_named_style("Good").unwrap();
        let bytes = wb.save(FileKind::Xlsx).unwrap();
        assert!(Package::read(&bytes).unwrap().text("xl/styles.xml").unwrap().contains("name=\"Good\""));
        let back = Workbook::open(&bytes, FileKind::Xlsx, "styles").unwrap();
        let st = back.model.get_cell_style(0, 2, 3).unwrap();
        assert_eq!(back.model.resolve_color(&st.fill.color), "#C6EFCE");
        assert_eq!(back.model.resolve_color(&st.font.color), "#006100");
    }

    #[test]
    fn structured_references_follow_new_grown_and_removed_tables() {
        let mut wb = data();
        let i = wb.create_table(0, (1, 1, 4, 3), true, "TableStyleMedium2", "Table", "Column").unwrap();
        let sum = |wb: &mut Workbook, r: i32| { wb.model.set_user_input(0, r, 6, "=SUM(Table1[金额])").unwrap(); wb.model.evaluate(); wb.model.get_formatted_cell_value(0, r, 6).unwrap() };
        assert_eq!(sum(&mut wb, 1), "35");
        // One on another sheet, and a plain relative range that is no table's.
        wb.model.new_sheet().unwrap();
        wb.model.set_user_input(1, 1, 1, "=SUM(Table1[金额])").unwrap();
        wb.model.set_user_input(0, 9, 6, "=SUM(C2:C4)").unwrap();
        // Typing below grows it; formulas already there and typed afterwards see the new row.
        wb.model.set_user_input(0, 5, 1, "北").unwrap();
        wb.model.set_user_input(0, 5, 3, "7").unwrap();
        assert!(wb.grow_table_for(0, 5, 3));
        assert_eq!(sum(&mut wb, 2), "42");
        let shown = |wb: &Workbook, s: u32, r: i32, c: i32| wb.model.get_formatted_cell_value(s, r, c).unwrap();
        assert_eq!((shown(&wb, 0, 1, 6), shown(&wb, 1, 1, 1), shown(&wb, 0, 9, 6)), ("42".into(), "42".into(), "35".into()));
        // A renamed header renames the column for new formulas.
        wb.model.set_user_input(0, 1, 3, "Amount").unwrap();
        wb.grow_table_for(0, 1, 3);
        wb.model.set_user_input(0, 3, 6, "=SUM(Table1[Amount])").unwrap();
        wb.model.evaluate();
        assert_eq!(wb.model.get_formatted_cell_value(0, 3, 6).unwrap(), "42");
        // Undo keeps IronCalc's copy in step with the model's.
        let mut h = WorkbookHistory::new(&wb);
        wb.resize_table(i, (1, 1, 3, 3)).unwrap();
        // 调整表格大小 shrinks the totals with it.
        wb.model.evaluate();
        assert_eq!(wb.model.get_cell_content(0, 1, 6).unwrap(), "=SUM($C$2:$C$3)");
        h.record(&wb);
        h.undo(&mut wb).unwrap();
        assert_eq!(wb.model.get_tables()["Table1"].reference, "A1:C5");
        wb.convert_table_to_range(i).unwrap();
        assert!(wb.model.get_tables().is_empty());
    }

    #[test]
    fn tables_grow_with_rows_columns_and_typing_and_paint_their_bands() {
        let mut wb = data();
        let i = wb.create_table(0, (1, 1, 4, 3), true, "TableStyleMedium2", "表", "列").unwrap();
        wb.insert_rows_at(0, 3, 2).unwrap();
        assert_eq!(wb.x.tables[i].range, (1, 1, 6, 3));
        wb.delete_rows_at(0, 2, 1).unwrap();
        assert_eq!(wb.x.tables[i].range, (1, 1, 5, 3));
        wb.model.insert_columns(0, 2, 1).unwrap();
        wb.x_adjust(0, false, 2, 1, true);
        assert_eq!(wb.x.tables[i].range, (1, 1, 5, 4));
        assert_eq!(wb.x.tables[i].columns.len(), 4);
        wb.model.set_user_input(0, 6, 1, "北").unwrap();
        assert!(wb.grow_table_for(0, 6, 1));
        assert_eq!(wb.x.tables[i].range, (1, 1, 6, 4));
        wb.model.set_user_input(0, 1, 5, "备注").unwrap();
        assert!(wb.grow_table_for(0, 1, 5));
        assert_eq!(wb.x.tables[i].columns.last().unwrap().name, "备注");
        assert!(!wb.grow_table_for(0, 20, 20));
        let head = wb.table_paint(0, 1, 1).unwrap();
        assert!(head.bold && head.fill.is_some() && head.color == Some(0xFFFFFF));
        let (a, b) = (wb.table_paint(0, 2, 1).unwrap(), wb.table_paint(0, 3, 1).unwrap());
        assert!(a.fill.is_some() && b.fill.is_none());
        wb.set_table_flag(i, TableFlag::RowStripes, false, "").unwrap();
        assert!(wb.table_paint(0, 2, 1).unwrap().fill.is_none());
        assert!(wb.table_paint(0, 9, 9).is_none());
        // Deleting the header row removes the table.
        wb.delete_rows_at(0, 1, 1).unwrap();
        assert!(wb.x.tables.is_empty());
    }
}
