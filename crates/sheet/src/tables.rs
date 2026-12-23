//! 套用表格格式: tables (`xl/tables/tableN.xml` behind `<tableParts>`)
//! with their style, banding, header filter buttons and totals row, growing
//! with inserted rows / columns and with typing just below or beside them.
//! IronCalc reads tables only for structured references (and drops their
//! style), so the full model lives on [`Ext`](crate::ext::Ext); untouched
//! tables keep their parts verbatim.

use crate::{Workbook, autofilter::{AutoFilter, FilterCol}, calc, column_name, printing::Rect};
use calc::expressions::{lexer::util::get_tokens, token::TokenType};
use pureoffice_opc::{Package, REL, Rel, next_rel_id, xml::{esc, parse}};
use std::collections::{BTreeSet, HashMap, HashSet};

/// A table and merged cells don't go together, whichever comes first.
pub const MERGED: &str = "表中不能有合并单元格 / A table can't contain merged cells";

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
    /// Without a 汇总行, nor what the columns said it holds.
    fn drop_totals(&mut self) {
        self.totals = false;
        for c in &mut self.columns {
            (c.totals_fn, c.totals_label) = (None, None);
            // A function of one's own is written out as a child.
            if let Some(a) = c.extra.find("<totalsRowFormula") {
                let end = |s: &str| c.extra[a..].find(s).map(|i| a + i + s.len());
                if let Some(b) = end("</totalsRowFormula>").or_else(|| end("/>")) { c.extra.replace_range(a..b, ""); }
            }
        }
    }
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
pub(crate) fn shift_filter_cols(f: &mut AutoFilter, from: u32, n: i32) {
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

/// `C2:C4` in a totals formula on `sheet` → `C2:C7`: the data rows of the
/// table's `cols`, resized. Only references: `"C2:C4"` is text.
fn swap_rows(f: &str, sheet: &str, cols: (i32, i32), old: (i32, i32), new: (i32, i32)) -> String {
    let Some(body) = f.strip_prefix('=') else { return f.to_string() };
    let chars: Vec<char> = body.chars().collect();
    let cell = |r: &calc::expressions::types::ParsedReference, row: i32| format!("{}{}{}{row}", if r.absolute_column { "$" } else { "" }, column_name(r.column), if r.absolute_row { "$" } else { "" });
    let (mut out, mut at) = (String::from("="), 0);
    for t in get_tokens(body) {
        let TokenType::Range { sheet: on, left, right } = &t.token else { continue };
        if (left.row, right.row) != old || ![left, right].iter().all(|r| (cols.0..=cols.1).contains(&r.column)) || on.as_ref().is_some_and(|s| !s.eq_ignore_ascii_case(sheet)) { continue }
        // Spaces and a sheet name before the cells stay as written.
        let (a, b) = (t.start as usize, t.end as usize);
        let cells = a + chars[a..b].iter().rposition(|c| *c == '!' || c.is_whitespace()).map_or(0, |i| i + 1);
        out.extend(&chars[at..cells]);
        out += &format!("{}:{}", cell(left, new.0), cell(right, new.1));
        at = b;
    }
    out.extend(&chars[at..]);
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
            if let Some(col) = t.columns.get_mut(i) { col.name = name; } else { let id = t.columns.iter().map(|c| c.id).max().unwrap_or(0) + 1; t.columns.push(TableColumn { id, name, ..Default::default() }); }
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
    /// `Table1[列]` in formulas follows; those formulas are recalculated.
    pub(crate) fn sync_calc_tables(&mut self, gone: &[String]) {
        let all = self.calc_tables(gone);
        if all != *self.model.get_tables() && self.model.set_tables(all) { self.auto_evaluate(); }
    }

    /// The model a file is written from, when not this one: `Table1[列]` must
    /// use the column names the table parts get, which the header cells give.
    pub(crate) fn model_for_file(&self) -> Result<Option<calc::UserModel<'static>>, String> {
        let all = self.calc_tables(&[]);
        let key = |t: &calc::types::Table| (t.sheet_name.clone(), t.reference.clone(), t.totals_row_count, t.columns.iter().map(|c| c.name.clone()).collect::<Vec<_>>());
        let had = self.model.get_tables();
        // Every formula needs a result to be written.
        let pending = self.model.has_pending_formulas();
        if !pending && all.len() == had.len() && all.iter().all(|(n, t)| had.get(n).is_some_and(|h| key(h) == key(t))) { return Ok(None) }
        let mut m = calc::UserModel::from_bytes(&self.model.to_bytes(), crate::LANG)?;
        m.set_tables(all);
        if pending { m.evaluate_pending(); }
        Ok(Some(m))
    }

    /// The tables as IronCalc should have them, less those `gone`.
    pub(crate) fn calc_tables(&self, gone: &[String]) -> HashMap<String, calc::types::Table> {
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
        all
    }

    /// Whether a table other than `own`, or a merged cell, has any of the
    /// cells of `rect`.
    fn taken(&self, sheet: u32, own: Option<usize>, rect: Rect) -> bool {
        let name = self.sheet_name(sheet);
        self.x.tables.iter().enumerate().any(|(i, t)| own != Some(i) && Some(&t.sheet) == name.as_ref() && overlaps(t.range, rect))
            || self.model.get_merged_cells(sheet).unwrap_or_default().iter().any(|m| overlaps((m.row, m.column, m.last_row(), m.last_column()), rect))
    }

    /// Whether `rect` has cells of a table: those can't be merged.
    pub fn meets_table(&self, sheet: u32, rect: Rect) -> bool {
        self.tables_on(sheet).iter().any(|(_, t)| overlaps(t.range, rect))
    }

    /// Whether table `own` (or a new one) can write over row `r` under `cols`.
    fn row_free(&self, sheet: u32, own: Option<usize>, r: i32, (c1, c2): (i32, i32)) -> bool {
        !self.taken(sheet, own, (r, c1, r, c2)) && (c1..=c2).all(|c| self.model.get_cell_content(sheet, r, c).unwrap_or_default().is_empty())
    }

    /// 套用表格格式 / 插入表格: `range` becomes a table. Without a header
    /// row one is added above (`col` names it: "列1" …).
    pub fn create_table(&mut self, sheet: u32, range: Rect, header: bool, style: &str, prefix: &str, col: &str) -> Result<usize, String> {
        let name = self.sheet_name(sheet).ok_or("no sheet")?;
        let (mut r1, c1, mut r2, c2) = range;
        if r2 < r1 || c2 < c1 || c2 - c1 > 16383 { return Err("无效的区域 / Invalid range".into()) }
        if self.x.tables.iter().any(|t| t.sheet == name && overlaps(t.range, range)) { return Err("表不能与其他表重叠 / Tables can't overlap".into()) }
        if self.taken(sheet, None, range) { return Err(MERGED.into()) }
        if !header {
            if r1 > 1 && self.row_free(sheet, None, r1 - 1, (c1, c2)) { r1 -= 1; } else { self.insert_rows_at(sheet, r1, 1)?; r2 += 1; }
            for (i, c) in (c1..=c2).enumerate() { self.model.set_user_input(sheet, r1, c, &format!("{col}{}", i + 1))?; }
        }
        if r2 == r1 {
            // A header alone gets a data row: the one below, when no other table has it.
            if self.taken(sheet, None, (r2 + 1, c1, r2 + 1, c2)) { self.insert_rows_at(sheet, r2 + 1, 1)?; }
            r2 += 1;
        }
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
        if flag == TableFlag::Totals { return self.all_or_nothing(|wb| wb.put_table_flag(i, flag, on, label)) }
        self.put_table_flag(i, flag, on, label)
    }

    fn put_table_flag(&mut self, i: usize, flag: TableFlag, on: bool, label: &str) -> Result<(), String> {
        let t = self.x.tables.get(i).ok_or("no table")?.clone();
        let sheet = self.sheet_names().iter().position(|n| *n == t.sheet).ok_or("no sheet")? as u32;
        let (mut t, mut shown) = (t, None);
        match flag {
            TableFlag::Totals if on != t.totals => {
                let (r1, c1, r2, c2) = t.range;
                if on {
                    let below = r2 + 1;
                    if !self.row_free(sheet, Some(i), below, (c1, c2)) { self.insert_rows_at(sheet, below, 1)?; }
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
                    t.drop_totals();
                }
            }
            TableFlag::Totals => {}
            TableFlag::RowStripes => t.row_stripes = on,
            TableFlag::ColStripes => t.col_stripes = on,
            TableFlag::FirstCol => t.first_col = on,
            TableFlag::LastCol => t.last_col = on,
            TableFlag::Filter => {
                if !on && t.filter.as_ref().is_some_and(|f| !f.cols.is_empty()) { shown = Some(t.data_rows()); }
                t.filter = on.then(|| AutoFilter { range: t.filter_range(), cols: vec![] });
            }
        }
        let fr = t.filter_range();
        if let Some(f) = &mut t.filter { f.range = fr; }
        self.x.tables[i] = t;
        if let Some((a, b)) = shown { self.refresh_hidden(sheet, true, a, b)?; }
        self.sync_calc_tables(&[]);
        // Manual calculation keeps its cached results until F9.
        self.auto_evaluate();
        Ok(())
    }

    /// 调整表格大小: same header row, at least one data row, no overlap. `range`
    /// takes in the 汇总行, which moves to its last row; data already there
    /// stays: rows that leave go below the totals, rows that join above them.
    /// No cell of it is merged, as in a new table.
    pub fn resize_table(&mut self, i: usize, range: Rect) -> Result<(), String> {
        self.all_or_nothing(|wb| wb.put_table_range(i, range))
    }

    fn put_table_range(&mut self, i: usize, range: Rect) -> Result<(), String> {
        let t = self.x.tables.get(i).ok_or("no table")?;
        if range.0 != t.range.0 || range.2 <= range.0 + t.totals as i32 || range.3 < range.1 { return Err("标题行必须保持不变，且至少有一行数据 / Keep the header row and at least one data row".into()) }
        if self.x.tables.iter().enumerate().any(|(j, o)| j != i && o.sheet == t.sheet && overlaps(o.range, range)) { return Err("表不能与其他表重叠 / Tables can't overlap".into()) }
        let sheet = self.sheet_names().iter().position(|n| *n == t.sheet).ok_or("no sheet")? as u32;
        if self.taken(sheet, Some(i), range) { return Err(MERGED.into()) }
        let (moves, grows) = (t.totals && range.2 != t.range.2, range.2 > t.range.2);
        let mut range = range;
        if moves {
            let filled = |wb: &Self, r: i32| (range.1..=range.3).any(|c| !wb.model.get_cell_content(sheet, r, c).unwrap_or_default().is_empty());
            let at = range.2 + (grows && filled(self, range.2)) as i32;
            if !self.row_free(sheet, Some(i), at, (range.1, range.3)) { self.insert_rows_at(sheet, at, 1)?; }
            range.2 = at;
        }
        let mut t = self.x.tables[i].clone();
        let (_, old_c1, from, old_c2) = t.range;
        let data = t.data_rows();
        // Rows the filter hid: those that leave the table must not stay hidden.
        let filtered = t.filter.as_ref().filter(|f| !f.cols.is_empty()).map(|_| data);
        // Columns keep their id, totals and filter by their place in the sheet.
        let mut next = t.columns.iter().map(|c| c.id).max().unwrap_or(0);
        let mut taken: Vec<String> = t.columns.iter().map(|c| c.name.clone()).collect();
        t.columns = (range.1..=range.3).map(|c| usize::try_from(c - old_c1).ok().and_then(|k| t.columns.get(k)).cloned().unwrap_or_else(|| {
            next += 1;
            taken.push(unique(&format!("Column{next}"), &taken));
            TableColumn { id: next, name: taken[taken.len() - 1].clone(), ..Default::default() }
        })).collect();
        t.range = range;
        let fr = t.filter_range();
        if let Some(f) = &mut t.filter { f.range = fr; shift_filter_cols(f, 0, old_c1 - range.1); f.cols.retain(|c| (c.col() as i32) <= range.3 - range.1); }
        self.sync_names(&mut t);
        // The totals of the columns that stay, over the new rows.
        let (k1, k2) = (old_c1.max(range.1), old_c2.min(range.3));
        let mut totals = vec![];
        if moves && k1 <= k2 {
            for c in k1..=k2 {
                let mut v = self.raw_input(sheet, from, c);
                if v.starts_with('=') { v = swap_rows(&v, &t.sheet, (old_c1, old_c2), data, t.data_rows()); }
                totals.push((c, v, self.model.get_cell_style(sheet, from, c)?));
            }
            self.model.range_clear_contents(&calc::expressions::types::Area { sheet, row: from, column: k1, width: k2 - k1 + 1, height: 1 })?;
        }
        let name = t.name.clone();
        self.x.tables[i] = t;
        self.drop_orphan_slicers();
        self.sync_calc_tables(&[]);
        if !totals.is_empty() {
            for (c, v, _) in totals.iter().filter(|x| !x.1.is_empty()) { self.model.set_user_input(sheet, range.2, *c, v)?; }
            // on_paste_styles works on the selection; put it back after.
            let (keep_sheet, (_, ar, ac), keep) = (self.model.get_selected_sheet(), self.model.get_selected_cell(), self.selection());
            self.model.set_selected_sheet(sheet)?;
            self.select((range.2, k1), (range.2, k2));
            let pasted = self.model.on_paste_styles(&[totals.into_iter().map(|x| x.2).collect()]);
            self.model.set_selected_sheet(keep_sheet)?;
            self.select((ar, ac), (if ar == keep.0 { keep.2 } else { keep.0 }, if ac == keep.1 { keep.3 } else { keep.1 }));
            pasted?;
        }
        if let Some((a, b)) = filtered {
            self.refresh_hidden(sheet, true, a, b)?;
            let prev = self.filter_table.replace(name);
            let r = self.apply_filter(sheet);
            self.filter_table = prev;
            r?;
        }
        if moves { self.auto_evaluate(); }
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
                if let Some(f) = self.table_text(&p, &own.font.color) { self.model.update_range_style(&area, "font.color", &format!("#{f:06X}"))?; }
                for (edge, line) in [("Bottom", p.bottom), ("Top", p.top)] {
                    let Some((col, double)) = line else { continue };
                    let item = serde_json::json!({ "style": if double { "double" } else { "thin" }, "color": format!("#{col:06X}") });
                    let ba: calc::BorderArea = serde_json::from_value(serde_json::json!({ "item": item, "type": edge })).map_err(|e| e.to_string())?;
                    self.model.set_area_with_border(&area, &ba)?;
                }
            }
        }
        self.x.tables.remove(i);
        if t.filter.as_ref().is_some_and(|f| !f.cols.is_empty()) { let (a, b) = t.data_rows(); self.refresh_hidden(sheet, true, a, b)?; }
        self.drop_orphan_slicers();
        self.sync_calc_tables(&[t.name]);
        Ok(())
    }

    /// Typing just below a table (without a totals row) or just right of
    /// it makes it grow, like the spreadsheet apps' auto-expansion.
    /// Also refreshes IronCalc's copy, since a header cell may have changed.
    pub fn grow_table_for(&mut self, sheet: u32, r: i32, c: i32) -> bool {
        let grew = self.grow_table(sheet, r, c);
        if !self.x.tables.is_empty() { self.sync_calc_tables(&[]); }
        grew
    }

    fn grow_table(&mut self, sheet: u32, r: i32, c: i32) -> bool {
        if self.model.get_cell_content(sheet, r, c).unwrap_or_default().is_empty() { return false }
        let Some(name) = self.sheet_name(sheet) else { return false };
        let Some(i) = self.x.tables.iter().position(|t| t.sheet == name && ((r == t.range.2 + 1 && !t.totals && (t.range.1..=t.range.3).contains(&c)) || (c == t.range.3 + 1 && (t.range.0..=t.range.2).contains(&r)))) else { return false };
        let mut range = self.x.tables[i].range;
        if r == range.2 + 1 { range.2 += 1 } else { range.3 += 1 }
        if self.taken(sheet, Some(i), range) { return false }
        let t = &mut self.x.tables[i];
        t.range = range;
        if let Some(f) = &mut t.filter { f.range = (range.0, range.1, range.2 - t.totals as i32, range.3); }
        let mut t = t.clone();
        self.sync_names(&mut t);
        self.x.tables[i] = t;
        true
    }

    /// The tables that stay when rows `a..=b` are deleted, but lose all their data.
    pub(crate) fn emptied_tables(&self, sheet: u32, a: i32, b: i32) -> Vec<usize> {
        self.tables_on(sheet).into_iter().filter(|(_, t)| {
            let (d1, d2) = t.data_rows();
            let goes = a <= t.range.0 && (t.header || b >= t.range.2);
            d1 <= d2 && a <= d1 && b >= d2 && !goes
        }).map(|(i, _)| i).collect()
    }

    /// Rows `a..=b` deleted, but for the first data row of each of `tables`,
    /// which stays blank: a table has at least one, and what refers to its
    /// columns still does.
    pub(crate) fn empty_tables(&mut self, sheet: u32, (a, b): (i32, i32), tables: &[usize]) -> Result<(), String> {
        let area = |(r1, c1, r2, c2): Rect| calc::expressions::types::Area { sheet, row: r1, column: c1, width: c2 - c1 + 1, height: r2 - r1 + 1 };
        let name = self.sheet_name(sheet).ok_or("no sheet")?;
        let keep: BTreeSet<i32> = tables.iter().map(|&i| self.x.tables[i].data_rows().0).collect();
        // The rows kept lose their comments, data tables and sparklines too.
        let folded = self.outline(sheet).folds(true);
        for &r in &keep {
            for insert in [false, true] { self.comments_adjust(sheet, true, r, 1, insert); }
            if let Some(s) = self.x.sheets.get_mut(&name) { for n in [-1, 1] { crate::whatif::shift(&mut s.data_tables, true, r, n); } }
            self.clear_sparklines(sheet, (r, 1, r, i32::MAX));
            // A filter hid it: there would be no row to see.
            if self.is_hidden(sheet, true, r) && !folded.iter().any(|g| g.contains(r)) { self.set_hidden(sheet, true, r, r, false)?; }
        }
        for m in self.model.get_merged_cells(sheet)?.iter().filter(|m| m.row >= a && m.last_row() <= b) { self.model.unmerge_cells(&area((m.row, m.column, m.last_row(), m.last_column())))?; }
        // All of them, or part of an array formula would be left.
        let (rows, cols) = self.used(sheet);
        if a <= rows { self.model.range_clear_contents(&area((a, 1, b.min(rows), cols)))?; }
        // The table's columns keep their look for the next record.
        for &r in &keep { for c in 1..=cols { if self.table_at(sheet, r, c).is_none() { self.model.range_clear_formatting(&area((r, c, r, c)))?; } } }
        let mut end = b;
        for &r in keep.iter().rev() {
            if r < end { self.take_rows(sheet, r + 1, end - r)?; }
            end = r - 1;
        }
        if a <= end { self.take_rows(sheet, a, end - a + 1)?; }
        Ok(())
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
                // The last row left is data, not the totals.
                if rows && t.totals && (d1..=d2).contains(&b) { t.drop_totals(); }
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

    /// The text colour a table style gives a cell whose own font colour is
    /// `own`: only one that is automatic, or as the Normal style has it. Black
    /// set by hand stays black.
    pub fn table_text(&self, paint: &TablePaint, own: &calc::types::Color) -> Option<u32> {
        let s = &self.model.get_model().workbook.styles;
        let normal = || {
            let xf = s.cell_styles.iter().find(|c| c.name.eq_ignore_ascii_case("normal")).map_or(0, |c| c.xf_id);
            let font = s.cell_style_xfs.get(xf as usize).map_or(0, |x| x.font_id);
            s.fonts.get(font as usize).is_some_and(|f| f.color == *own)
        };
        paint.color.filter(|_| *own == calc::types::Color::None || normal())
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

    /// Rows a table takes beside its own may be blank and still another's.
    #[test]
    fn tables_do_not_take_rows_from_their_neighbours() {
        let table = |wb: &mut Workbook, range, header| wb.create_table(0, range, header, "TableStyleMedium2", "T", "Col").unwrap();
        let ranges = |wb: &Workbook| wb.x.tables.iter().map(|t| t.range).collect::<Vec<_>>();
        let cell = |wb: &Workbook, r, c| wb.model.get_cell_content(0, r, c).unwrap();
        // A1:B3 ends in a blank row; the table made of A4:B5 has no header.
        let mut wb = Workbook::new("tables");
        for (r, c, v) in [(1, 1, "a"), (1, 2, "b"), (2, 1, "1"), (4, 1, "x"), (5, 2, "y")] { wb.model.set_user_input(0, r, c, v).unwrap(); }
        table(&mut wb, (1, 1, 3, 2), true);
        table(&mut wb, (4, 1, 5, 2), false);
        assert_eq!(ranges(&wb), [(1, 1, 3, 2), (4, 1, 6, 2)]);
        assert_eq!([(3, 1), (4, 1), (4, 2), (5, 1), (6, 2)].map(|(r, c)| cell(&wb, r, c)), ["", "Col1", "Col2", "x", "y"]);
        let back = Workbook::open(&wb.save(FileKind::Xlsx).unwrap(), FileKind::Xlsx, "tables").unwrap();
        assert_eq!(ranges(&back), ranges(&wb));
        // A free blank row is used as before, one in a merged cell is not.
        let mut wb = Workbook::new("tables");
        for r in [4, 9] { wb.model.set_user_input(0, r, 1, "x").unwrap(); }
        wb.model.merge_cells(&calc::expressions::types::Area { sheet: 0, row: 7, column: 1, width: 2, height: 2 }).unwrap();
        table(&mut wb, (9, 1, 10, 2), false);
        table(&mut wb, (4, 1, 5, 2), false);
        assert_eq!(ranges(&wb), [(9, 1, 11, 2), (3, 1, 5, 2)]);
        // A header alone, and a 汇总行, right above a table without headers.
        let mut wb = Workbook::new("tables");
        for (r, c, v) in [(1, 1, "a"), (2, 1, "h"), (3, 1, "1")] { wb.model.set_user_input(0, r, c, v).unwrap(); }
        table(&mut wb, (2, 1, 3, 1), true);
        table(&mut wb, (1, 1, 1, 1), true);
        assert_eq!((ranges(&wb), cell(&wb, 3, 1)), (vec![(3, 1, 4, 1), (1, 1, 2, 1)], "h".into()));
        wb.x.tables[0].header = false;
        wb.model.set_user_input(0, 3, 1, "").unwrap();
        wb.set_table_flag(1, TableFlag::Totals, true, "Sum").unwrap();
        assert_eq!((ranges(&wb), cell(&wb, 3, 1), cell(&wb, 5, 1)), (vec![(4, 1, 5, 1), (1, 1, 3, 1)], "Sum".into(), "1".into()));
        wb.resize_table(1, (1, 1, 3, 1)).unwrap();
        assert_eq!(ranges(&wb), [(4, 1, 5, 1), (1, 1, 3, 1)]);
    }

    /// Merged cells are refused in a table that grows as in a new one.
    #[test]
    fn a_table_does_not_grow_into_merged_cells() {
        let ranges = |wb: &Workbook| wb.x.tables.iter().map(|t| t.range).collect::<Vec<_>>();
        let merge = |wb: &mut Workbook, (r1, c1, r2, c2): Rect| wb.model.merge_cells(&calc::expressions::types::Area { sheet: 0, row: r1, column: c1, width: c2 - c1 + 1, height: r2 - r1 + 1 }).unwrap();
        for totals in [false, true] {
            let mut wb = Workbook::new("tables");
            wb.fill(0, &[vec!["a".into(), "b".into()], vec!["1".into(), "2".into()], vec!["3".into(), "4".into()]]).unwrap();
            wb.create_table(0, (1, 1, 3, 2), true, "TableStyleMedium2", "Table", "Col").unwrap();
            if totals { wb.set_table_flag(0, TableFlag::Totals, true, "Sum").unwrap(); }
            let end = 3 + totals as i32;
            merge(&mut wb, (end + 1, 1, end + 1, 2));
            merge(&mut wb, (2, 4, 3, 4));
            let before = wb.x.tables.clone();
            // Rows, columns, and a merged cell in the middle of what is added.
            for range in [(1, 1, end + 1, 2), (1, 1, end + 3, 2), (1, 1, end, 4), (1, 1, end + 1, 1)] {
                assert_eq!(wb.resize_table(0, range), Err(MERGED.into()), "{range:?}");
                assert_eq!(wb.x.tables, before);
            }
            // Typing there doesn't take the table along either.
            wb.model.set_user_input(0, end + 1, 1, "x").unwrap();
            assert!(!wb.grow_table_for(0, end + 1, 1));
            assert!(wb.meets_table(0, (3, 2, 9, 9)) && !wb.meets_table(0, (end + 1, 1, end + 1, 2)));
            // Next to the merged cells there is room.
            wb.resize_table(0, (1, 1, end, 3)).unwrap();
            assert_eq!(ranges(&wb), [(1, 1, end, 3)]);
            let back = Workbook::open(&wb.save(FileKind::Xlsx).unwrap(), FileKind::Xlsx, "tables").unwrap();
            assert_eq!((ranges(&back), back.model.get_merged_cells(0).unwrap().len()), (ranges(&wb), 2));
        }
    }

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

    /// A table style colours only text whose colour is automatic (or as 常规
    /// has it, the way Excel writes it): black set by hand stays black, also
    /// through a file and in the cells 转换为区域 leaves.
    #[test]
    fn black_set_by_hand_keeps_its_colour_in_a_table() {
        use calc::types::Color;
        let mut wb = data();
        let i = wb.create_table(0, (1, 1, 4, 3), true, "TableStyleMedium2", "表", "列").unwrap();
        let cell = |c| calc::expressions::types::Area { sheet: 0, row: 1, column: c, width: 1, height: 1 };
        wb.model.update_range_style(&cell(2), "font.color", "#000000").unwrap();
        wb.model.update_range_style(&cell(2), "fill.bg_color", "#FFFFFF").unwrap();
        wb.model.update_range_style(&cell(3), "font.color", "#C00000").unwrap();
        let text = |wb: &Workbook| [1, 2, 3].map(|c| wb.table_text(&wb.table_paint(0, 1, c).unwrap(), &wb.model.get_cell_style(0, 1, c).unwrap().font.color));
        assert_eq!(text(&wb), [Some(0xFFFFFF), None, None]);
        let bytes = wb.save(FileKind::Xlsx).unwrap();
        let mut back = Workbook::open(&bytes, FileKind::Xlsx, "tables").unwrap();
        assert_eq!(text(&back), text(&wb));
        // Excel's own files: every font says `theme="1"`, 常规's too.
        let mut pkg = Package::read(&bytes).unwrap();
        let mut styles = pkg.text("xl/styles.xml").unwrap();
        let (a, b) = (styles.find("<fonts").unwrap(), styles.find("</fonts>").unwrap());
        let first = a + styles[a..b].find("</font>").unwrap();
        assert!(!styles[a..first].contains("<color"), "{styles}");
        styles.insert_str(first, "<color theme=\"1\"/>");
        pkg.put("xl/styles.xml", styles, None);
        let excel = Workbook::open(&pkg.write(), FileKind::Xlsx, "tables").unwrap();
        assert_eq!(excel.model.get_cell_style(0, 1, 1).unwrap().font.color, Color::Theme(1, 0.));
        assert_eq!(text(&excel), text(&wb));
        for wb in [&mut wb, &mut back] {
            wb.convert_table_to_range(i).unwrap();
            assert_eq!([1, 2, 3].map(|c| wb.model.resolve_color(&wb.model.get_cell_style(0, 1, c).unwrap().font.color)), ["#FFFFFF", "#000000", "#C00000"]);
        }
    }

    #[test]
    fn resizing_a_filtered_table_releases_the_rows_that_leave() {
        let mut wb = data();
        let i = wb.create_table(0, (1, 1, 4, 3), true, "TableStyleMedium2", "表", "列").unwrap();
        let hidden = |wb: &Workbook| (2..=5).filter(|&r| wb.model.get_model().is_row_hidden(0, r).unwrap()).collect::<Vec<_>>();
        let pick = |wb: &mut Workbook, col: i32, v: &str| {
            let prev = wb.filter_table.replace("表1".into());
            wb.model.set_selected_cell(2, 1).unwrap();
            wb.filter_values(col, Some([v.to_string()].into_iter().collect())).unwrap();
            wb.filter_table = prev;
        };
        pick(&mut wb, 2, "乙");
        assert_eq!(hidden(&wb), [2, 4]);
        // Row 4 leaves and shows; row 2 is still filtered out.
        wb.resize_table(i, (1, 1, 3, 3)).unwrap();
        assert_eq!(hidden(&wb), [2]);
        assert_eq!(wb.x.tables[i].filter.as_ref().unwrap().cols.len(), 1);
        // Back again the filter covers it; without its column it hides nothing.
        wb.resize_table(i, (1, 1, 4, 3)).unwrap();
        assert_eq!(hidden(&wb), [2, 4]);
        wb.resize_table(i, (1, 1, 4, 1)).unwrap();
        assert!(hidden(&wb).is_empty() && wb.x.tables[i].filter.as_ref().unwrap().cols.is_empty());
        // Rows hidden by hand in an unfiltered table are not the filter's.
        wb.model.set_rows_hidden(0, 4, 4, true).unwrap();
        wb.resize_table(i, (1, 1, 3, 1)).unwrap();
        assert_eq!(hidden(&wb), [4]);
    }

    #[test]
    fn resizing_moves_the_totals_row_and_keeps_the_data() {
        let mut wb = data();
        let i = wb.create_table(0, (1, 1, 4, 3), true, "TableStyleMedium2", "表", "列").unwrap();
        wb.set_table_flag(i, TableFlag::Totals, true, "汇总").unwrap();
        wb.model.update_range_style(&calc::expressions::types::Area { sheet: 0, row: 5, column: 3, width: 1, height: 1 }, "num_fmt", "0.00").unwrap();
        wb.model.set_user_input(0, 1, 6, "=SUM($C$3:$C$4)").unwrap();
        wb.model.evaluate();
        let row = |wb: &Workbook, r: i32| (1..=3).map(|c| wb.model.get_formatted_cell_value(0, r, c).unwrap()).collect::<Vec<_>>().join(",");
        let cell = |wb: &Workbook, r: i32, c: i32| wb.model.get_cell_content(0, r, c).unwrap();
        // Shrunk to one data row: the totals move up, the rows that leave go below them.
        assert!(wb.resize_table(i, (1, 1, 2, 3)).is_err(), "no data row left");
        wb.resize_table(i, (1, 1, 3, 3)).unwrap();
        assert_eq!((wb.x.tables[i].range, wb.x.tables[i].data_rows()), ((1, 1, 3, 3), (2, 2)));
        assert_eq!([2, 3, 4, 5, 6].map(|r| row(&wb, r)), ["东,甲,10", "汇总,,10.00", "东,乙,20", "西,甲,5", ",,"]);
        assert_eq!((cell(&wb, 3, 3), cell(&wb, 1, 6)), ("=SUBTOTAL(109,C2:C2)".into(), "=SUM($C$4:$C$5)".into()));
        // Grown over them again: they join above the totals.
        wb.resize_table(i, (1, 1, 5, 3)).unwrap();
        assert_eq!(wb.x.tables[i].range, (1, 1, 6, 3));
        assert_eq!([3, 4, 5, 6].map(|r| row(&wb, r)), [",,", "东,乙,20", "西,甲,5", "汇总,,35.00"]);
        assert_eq!(cell(&wb, 6, 3), "=SUBTOTAL(109,C2:C5)");
        // Over blank rows they take the last one.
        wb.resize_table(i, (1, 1, 8, 3)).unwrap();
        assert_eq!((wb.x.tables[i].range, row(&wb, 6), row(&wb, 8)), ((1, 1, 8, 3), ",,".into(), "汇总,,35.00".into()));
        // Turning them off clears only them.
        wb.set_table_flag(i, TableFlag::Totals, false, "").unwrap();
        assert_eq!([2, 4, 5, 8].map(|r| row(&wb, r)), ["东,甲,10", "东,乙,20", "西,甲,5", ",,"]);
    }

    #[test]
    fn resizing_the_left_edge_keeps_columns_filters_and_totals() {
        let mut wb = data();
        let i = wb.create_table(0, (1, 1, 4, 3), true, "TableStyleMedium2", "表", "列").unwrap();
        wb.set_table_flag(i, TableFlag::Totals, true, "汇总").unwrap();
        let prev = wb.filter_table.replace("表1".into());
        wb.model.set_selected_cell(2, 1).unwrap();
        wb.filter_values(2, Some(["乙".to_string()].into_iter().collect())).unwrap();
        wb.filter_table = prev;
        let ids: Vec<u32> = wb.x.tables[i].columns.iter().map(|c| c.id).collect();
        let hidden = |wb: &Workbook| (2..=5).filter(|&r| wb.model.get_model().is_row_hidden(0, r).unwrap()).collect::<Vec<_>>();
        wb.resize_table(i, (1, 2, 5, 3)).unwrap();
        let t = &wb.x.tables[i];
        assert_eq!(t.columns.iter().map(|c| (c.id, c.name.as_str(), c.totals_fn.as_deref())).collect::<Vec<_>>(), [(ids[1], "产品", None), (ids[2], "金额", Some("sum"))]);
        assert_eq!((t.filter.as_ref().unwrap().cols[0].col(), hidden(&wb)), (0, vec![2, 4]));
        // Back out to the left: a new column, the others as they were.
        wb.resize_table(i, (1, 1, 5, 3)).unwrap();
        let t = &wb.x.tables[i];
        assert_eq!(t.columns.iter().map(|c| c.name.as_str()).collect::<Vec<_>>(), ["地区", "产品", "金额"]);
        assert!(t.columns[0].id > ids[2] && t.columns[2].totals_fn.is_some());
        assert_eq!((t.filter.as_ref().unwrap().cols[0].col(), hidden(&wb)), (1, vec![2, 4]));
    }

    #[test]
    fn totals_formulas_follow_the_data_rows() {
        let swap = |f: &str| swap_rows(f, "数据 1", (1, 3), (2, 4), (2, 7));
        assert_eq!(swap("=SUM(C2:C4)/$C$2:$C$4+C$2:C$4"), "=SUM(C2:C7)/$C$2:$C$7+C$2:C$7");
        // Text is no reference, also with quotes and Chinese in it.
        assert_eq!(swap("=COUNTIF(C2:C4,\"C2:C4\")"), "=COUNTIF(C2:C7,\"C2:C4\")");
        assert_eq!(swap("=\"金额\"\"C2:C4\"\"\"& SUM( $A2:B$4 , '数据 1'!C2:C4 )&\"C2:C4\""), "=\"金额\"\"C2:C4\"\"\"& SUM( $A2:B$7 , '数据 1'!C2:C7 )&\"C2:C4\"");
        for f in ["=AC2:C4", "=C2:C40", "=Sheet2!C2:C4", "='C2:C4'!A1", "=SUM(C2:C3)", "=SUBTOTAL(109,Table1[金额])", "=SUM(Table1[C2:C4])", "C2:C4"] { assert_eq!(swap(f), f); }
    }

    /// 调整表格大小 moves a custom totals formula: its range grows, its
    /// criterion stays what it was.
    #[test]
    fn resizing_keeps_the_text_in_a_custom_totals_formula() {
        let mut wb = Workbook::new("custom");
        for (r, row) in [["名称", "区域"], ["甲", "B2:B4"], ["乙", "x"], ["丙", "B2:B4"]].iter().enumerate() { for (c, v) in row.iter().enumerate() { wb.model.set_user_input(0, r as i32 + 1, c as i32 + 1, v).unwrap(); } }
        let i = wb.create_table(0, (1, 1, 4, 2), true, "TableStyleMedium2", "Table", "Column").unwrap();
        wb.set_table_flag(i, TableFlag::Totals, true, "汇总").unwrap();
        wb.model.set_user_input(0, 5, 2, "=COUNTIF(B2:B4,\"B2:B4\")").unwrap();
        wb.model.evaluate();
        assert_eq!(wb.model.get_formatted_cell_value(0, 5, 2).unwrap(), "2");
        wb.resize_table(i, (1, 1, 8, 2)).unwrap();
        assert_eq!((wb.model.get_cell_content(0, 8, 2).unwrap(), wb.model.get_formatted_cell_value(0, 8, 2).unwrap()), ("=COUNTIF(B2:B7,\"B2:B4\")".into(), "2".into()));
    }

    #[test]
    fn structured_references_follow_new_grown_and_removed_tables() {
        let mut wb = data();
        let i = wb.create_table(0, (1, 1, 4, 3), true, "TableStyleMedium2", "Table", "Column").unwrap();
        let sum = |wb: &mut Workbook, r: i32| { wb.model.set_user_input(0, r, 6, "=SUM(Table1[金额])").unwrap(); wb.model.evaluate(); wb.model.get_formatted_cell_value(0, r, 6).unwrap() };
        assert_eq!(sum(&mut wb, 1), "35");
        // One on another sheet, and the same cells named as a fixed range.
        wb.model.new_sheet().unwrap();
        wb.model.set_user_input(1, 1, 1, "=SUM(Table1[金额])").unwrap();
        wb.model.set_user_input(0, 9, 6, "=SUM($C$2:$C$4)").unwrap();
        // Typing below grows it; formulas already there and typed afterwards see the new row.
        wb.model.set_user_input(0, 5, 1, "北").unwrap();
        wb.model.set_user_input(0, 5, 3, "7").unwrap();
        assert!(wb.grow_table_for(0, 5, 3));
        assert_eq!(sum(&mut wb, 2), "42");
        let shown = |wb: &Workbook, s: u32, r: i32, c: i32| wb.model.get_formatted_cell_value(s, r, c).unwrap();
        assert_eq!((shown(&wb, 0, 1, 6), shown(&wb, 1, 1, 1), shown(&wb, 0, 9, 6)), ("42".into(), "42".into(), "35".into()));
        let formula = |wb: &Workbook, r: i32| wb.model.get_cell_content(0, r, 6).unwrap();
        assert_eq!((formula(&wb, 1), formula(&wb, 9)), ("=SUM(Table1[金额])".into(), "=SUM($C$2:$C$4)".into()));
        assert_eq!(wb.precedents(0, 1, 6)[0].range, (2, 3, 5, 3));
        // A renamed header renames the column in formulas, there and new.
        wb.model.set_user_input(0, 1, 3, "Amount").unwrap();
        wb.grow_table_for(0, 1, 3);
        wb.model.set_user_input(0, 3, 6, "=SUM(Table1[Amount])").unwrap();
        wb.model.evaluate();
        assert_eq!(wb.model.get_formatted_cell_value(0, 3, 6).unwrap(), "42");
        assert_eq!((formula(&wb, 1), shown(&wb, 0, 1, 6)), ("=SUM(Table1[Amount])".into(), "42".into()));
        // Undo keeps IronCalc's copy in step with the model's.
        let mut h = WorkbookHistory::new(&wb);
        wb.resize_table(i, (1, 1, 3, 3)).unwrap();
        // 调整表格大小 shrinks the totals with it.
        assert_eq!((shown(&wb, 0, 1, 6), shown(&wb, 0, 9, 6)), ("30".into(), "35".into()));
        h.record(&wb);
        h.undo(&mut wb).unwrap();
        assert_eq!(wb.model.get_tables()["Table1"].reference, "A1:C5");
        assert_eq!(shown(&wb, 0, 1, 6), "42");
        // Without the table the formula keeps its cells.
        wb.convert_table_to_range(i).unwrap();
        assert!(wb.model.get_tables().is_empty());
        assert_eq!((formula(&wb, 1), shown(&wb, 0, 1, 6)), ("=SUM($C$2:$C$5)".into(), "42".into()));
    }

    /// A header renamed to another column's name: formulas stay with their columns.
    #[test]
    fn structured_references_keep_their_column_when_another_takes_its_name() {
        let mut wb = data();
        let i = wb.create_table(0, (1, 1, 4, 3), true, "TableStyleMedium2", "Table", "Column").unwrap();
        wb.model.set_user_input(0, 1, 6, "=SUM(Table1[金额])").unwrap();
        wb.model.set_user_input(0, 2, 6, "=COUNTA(Table1[[产品]:[金额]])").unwrap();
        wb.model.evaluate();
        let at = |wb: &Workbook, r: i32| (wb.model.get_cell_content(0, r, 6).unwrap(), wb.model.get_formatted_cell_value(0, r, 6).unwrap());
        wb.model.set_user_input(0, 1, 1, "金额").unwrap();
        wb.grow_table_for(0, 1, 1);
        assert_eq!((at(&wb, 1), at(&wb, 2)), (("=SUM(Table1[金额2])".into(), "35".into()), ("=COUNTA(Table1[[产品]:[金额2]])".into(), "6".into())));
        // The first column leaves and the last one gets its name back.
        wb.resize_table(i, (1, 2, 4, 3)).unwrap();
        assert_eq!(at(&wb, 1), ("=SUM(Table1[金额])".into(), "35".into()));
        // In again on the left, taking the name.
        wb.resize_table(i, (1, 1, 4, 3)).unwrap();
        assert_eq!(at(&wb, 1), ("=SUM(Table1[金额2])".into(), "35".into()));
    }

    #[test]
    fn structured_references_survive_structure_edits_copies_and_files() {
        let mut wb = data();
        let i = wb.create_table(0, (1, 1, 4, 3), true, "TableStyleMedium2", "Table", "Column").unwrap();
        wb.model.set_user_input(0, 8, 6, "=SUM(Table1[金额])").unwrap();
        wb.model.set_user_input(0, 8, 7, "=COUNTA(Table1[[地区]:[产品]])").unwrap();
        let at = |wb: &Workbook, s: u32, r: i32| (wb.model.get_cell_content(s, r, 6).unwrap(), wb.model.get_formatted_cell_value(s, r, 6).unwrap());
        // Rows in, the first record out, a column before the table.
        wb.insert_rows_at(0, 3, 1).unwrap();
        wb.model.set_user_input(0, 3, 3, "100").unwrap();
        assert_eq!(at(&wb, 0, 9), ("=SUM(Table1[金额])".into(), "135".into()));
        wb.delete_rows_at(0, 2, 1).unwrap();
        assert_eq!(at(&wb, 0, 8), ("=SUM(Table1[金额])".into(), "125".into()));
        // A copy of the sheet sums its own table.
        let copy = wb.copy_sheet(0, None).unwrap();
        assert_eq!(at(&wb, copy, 8), ("=SUM(Table1_2[金额])".into(), "125".into()));
        wb.model.set_user_input(copy, 2, 3, "1").unwrap();
        assert_eq!((at(&wb, 0, 8).1, at(&wb, copy, 8).1), ("125".into(), "26".into()));
        // A header changed without the table hearing of it: the file agrees with itself.
        wb.model.set_user_input(0, 1, 3, "Amount").unwrap();
        let bytes = wb.save(FileKind::Xlsx).unwrap();
        let pkg = Package::read(&bytes).unwrap();
        let sheet = pkg.text("xl/worksheets/sheet1.xml").unwrap();
        assert!(sheet.contains("SUM(Table1[Amount])") && sheet.contains("COUNTA(Table1[[地区]:[产品]])"), "{sheet}");
        // Opened again they are still the table's, and grow with it.
        let mut back = Workbook::open(&bytes, FileKind::Xlsx, "tables").unwrap();
        assert_eq!(at(&back, 0, 8), ("=SUM(Table1[Amount])".into(), "125".into()));
        back.model.set_user_input(0, 5, 3, "9").unwrap();
        assert!(back.grow_table_for(0, 5, 3));
        assert_eq!((at(&back, 0, 8).1, back.model.get_formatted_cell_value(0, 8, 7).unwrap()), ("134".into(), "4".into()));
        // XLS has no such references: the cells are written.
        let xls = Workbook::open(&back.save(FileKind::Xls).unwrap(), FileKind::Xls, "tables").unwrap();
        assert_eq!(at(&xls, 0, 8), ("=SUM($C$2:$C$5)".into(), "134".into()));
        // The column gone, so is the reference.
        assert_eq!(wb.x.tables[i].range, (1, 1, 4, 3));
        wb.model.delete_columns(0, 3, 1).unwrap();
        wb.x_adjust(0, false, 3, 1, false);
        assert!(wb.model.get_cell_content(0, 8, 5).unwrap().contains("#REF!"));
    }

    /// 汇总行 deleted with its sheet row, alone or with data rows above it: the
    /// table goes on without one, and its last record stays data.
    #[test]
    fn deleting_the_totals_row_turns_it_off() {
        for (at, n, rows) in [(5, 1, 4), (4, 2, 3), (5, 3, 4)] {
            let mut wb = data();
            let i = wb.create_table(0, (1, 1, 4, 3), true, "TableStyleMedium2", "Table", "列").unwrap();
            wb.set_table_flag(i, TableFlag::Totals, true, "汇总").unwrap();
            wb.x.tables[i].columns[2].extra = "<calculatedColumnFormula>1+1</calculatedColumnFormula><totalsRowFormula>SUM(1)</totalsRowFormula>".into();
            wb.model.set_user_input(0, 1, 8, "=SUM(Table1[金额])").unwrap();
            let amounts = |wb: &Workbook| (2..=rows).map(|r| wb.number_at(0, r, 3).unwrap()).sum::<f64>();
            wb.delete_rows_at(0, at, n).unwrap();
            let t = wb.x.tables[i].clone();
            assert_eq!((t.range, t.totals, t.data_rows()), ((1, 1, rows, 3), false, (2, rows)));
            assert_eq!(t.filter.as_ref().map(|f| f.range), Some((1, 1, rows, 3)));
            assert!(t.columns.iter().all(|c| c.totals_fn.is_none() && c.totals_label.is_none()));
            assert_eq!(t.columns[2].extra, "<calculatedColumnFormula>1+1</calculatedColumnFormula>");
            assert_eq!(wb.number_at(0, 1, 8), Some(amounts(&wb)), "the last record counts");
            // Off already: unchecking it takes no record away.
            let last = |wb: &Workbook| (1..=3).map(|c| wb.model.get_cell_content(0, rows, c).unwrap()).collect::<Vec<_>>();
            let before = last(&wb);
            wb.set_table_flag(i, TableFlag::Totals, false, "汇总").unwrap();
            assert_eq!((last(&wb), wb.x.tables[i].range), (before, (1, 1, rows, 3)));
            let back = Workbook::open(&wb.save(FileKind::Xlsx).unwrap(), FileKind::Xlsx, "tables").unwrap();
            assert_eq!((back.x.tables[0].range, back.x.tables[0].totals, back.number_at(0, 1, 8)), ((1, 1, rows, 3), false, Some(amounts(&wb))));
        }
        // Only data rows deleted: the totals row stays one.
        let mut wb = data();
        let i = wb.create_table(0, (1, 1, 4, 3), true, "TableStyleMedium2", "Table", "列").unwrap();
        wb.set_table_flag(i, TableFlag::Totals, true, "汇总").unwrap();
        wb.delete_rows_at(0, 4, 1).unwrap();
        let t = &wb.x.tables[i];
        assert_eq!((t.range, t.totals, t.columns[2].totals_fn.as_deref()), ((1, 1, 4, 3), true, Some("sum")));
    }

    /// Formulas over the records go on over those left, whichever are deleted.
    #[test]
    fn totals_and_sums_follow_when_the_first_or_last_record_goes() {
        let read = |wb: &Workbook, r: i32, c: i32| (wb.model.get_cell_content(0, r, c).unwrap(), wb.number_at(0, r, c));
        for (at, n, end, sum) in [(4, 1, 3, 30.0), (2, 1, 3, 25.0), (3, 2, 2, 10.0), (2, 2, 2, 5.0), (3, 1, 3, 15.0)] {
            let mut wb = data();
            let i = wb.create_table(0, (1, 1, 4, 3), true, "TableStyleMedium2", "Table", "列").unwrap();
            wb.set_table_flag(i, TableFlag::Totals, true, "汇总").unwrap();
            for (c, f) in [(6, "=SUM(C2:C4)"), (7, "=SUM(Table1[金额])"), (8, "=COUNTA(Table1[#Data])")] { wb.model.set_user_input(0, 1, c, f).unwrap(); }
            wb.delete_rows_at(0, at, n).unwrap();
            let file = Workbook::open(&wb.save(FileKind::Xlsx).unwrap(), FileKind::Xlsx, "tables").unwrap();
            for wb in [&wb, &file] {
                assert_eq!(read(wb, end + 1, 3), (format!("=SUBTOTAL(109,C2:C{end})"), Some(sum)), "{at} {n}");
                assert_eq!(read(wb, 1, 6), (format!("=SUM(C2:C{end})"), Some(sum)));
                assert_eq!(read(wb, 1, 7), ("=SUM(Table1[金额])".into(), Some(sum)));
                assert_eq!(read(wb, 1, 8).1, Some(3.0 * (end - 1) as f64));
            }
        }
        // The first and the last column.
        for (at, left) in [(1, ["产品", "金额"]), (3, ["地区", "产品"])] {
            let mut wb = data();
            wb.create_table(0, (1, 1, 4, 3), true, "TableStyleMedium2", "Table", "列").unwrap();
            for (c, f) in [(6, "=COUNTA(A2:C4)"), (7, "=COUNTA(Table1[#Data])"), (8, "=COUNTA(Table1[[地区]:[金额]])")] { wb.model.set_user_input(0, 1, c, f).unwrap(); }
            wb.model.delete_columns(0, at, 1).unwrap();
            wb.x_adjust(0, false, at, 1, false);
            assert_eq!(wb.x.tables[0].columns.iter().map(|c| c.name.as_str()).collect::<Vec<_>>(), left);
            assert_eq!([5, 6, 7].map(|c| read(&wb, 1, c).1), [Some(6.0); 3]);
            assert_eq!([5, 6, 7].map(|c| read(&wb, 1, c).0), ["=COUNTA(A2:B4)", "=COUNTA(Table1[#Data])", "=COUNTA($A$2:$B$4)"]);
        }
    }

    /// Deleting every record leaves a blank one: a table of only a header isn't one.
    #[test]
    fn deleting_every_record_leaves_a_blank_row() {
        let text = |wb: &Workbook, r: i32, c: i32| wb.model.get_cell_content(0, r, c).unwrap();
        let cell = |r: i32, c: i32| calc::expressions::types::Area { sheet: 0, row: r, column: c, width: 1, height: 1 };
        // The rows deleted, and whether there is a totals row before and after.
        for (at, n, totals, stays) in [(2, 3, false, false), (2, 5, false, false), (2, 3, true, true), (2, 4, true, false), (2, 6, true, false)] {
            let mut wb = data();
            let i = wb.create_table(0, (1, 1, 4, 3), true, "TableStyleMedium2", "Table", "列").unwrap();
            wb.set_table_flag(i, TableFlag::Totals, totals, "汇总").unwrap();
            wb.model.update_range_style(&cell(2, 3), "num_fmt", "0.00").unwrap();
            wb.model.set_user_input(0, 1, 8, "=SUM(Table1[金额])").unwrap();
            // Beside the table, and below it.
            for r in 2..=4 { wb.model.set_user_input(0, r, 5, "旁").unwrap(); wb.model.update_range_style(&cell(r, 5), "font.b", "true").unwrap(); }
            wb.model.set_user_input(0, 9, 1, "下").unwrap();
            wb.model.merge_cells(&calc::expressions::types::Area { width: 2, height: 2, ..cell(2, 6) }).unwrap();
            for r in [2, 9] { wb.set_comment(0, r, 1, "我", "注").unwrap(); }
            wb.add_sparklines(0, crate::sparklines::SparkKind::Line, (0, (2, 3, 4, 3)), (2, 4, 2, 4)).unwrap();
            wb.delete_rows_at(0, at, n).unwrap();
            let t = wb.x.tables[i].clone();
            let end = 2 + stays as i32;
            assert_eq!((t.range, t.totals, t.data_rows(), t.filter.as_ref().map(|f| f.range)), ((1, 1, end, 3), stays, (2, 2), Some((1, 1, 2, 3))), "{at} {n}");
            assert!((1..=8).all(|c| text(&wb, 2, c).is_empty()) && wb.comment_at(0, 2, 1).is_none() && wb.x.sparklines.is_empty() && wb.model.get_merged_cells(0).unwrap().is_empty());
            let style = |c: i32| wb.model.get_cell_style(0, 2, c).unwrap();
            assert_eq!((style(3).num_fmt.as_str(), style(5).font.b), ("0.00", false));
            // One row fewer goes than was asked for.
            assert_eq!((text(&wb, 9 - n + 1, 1).as_str(), wb.comment_at(0, 9 - n + 1, 1).is_some()), ("下", true));
            if stays { assert_eq!((text(&wb, 3, 1).as_str(), text(&wb, 3, 3).as_str(), wb.number_at(0, 3, 3)), ("汇总", "=SUBTOTAL(109,C2:C2)", Some(0.0))); }
            // The next record counts again, here and in the file.
            assert_eq!((text(&wb, 1, 8).as_str(), wb.number_at(0, 1, 8)), ("=SUM(Table1[金额])", Some(0.0)));
            wb.model.set_user_input(0, 2, 3, "7").unwrap();
            let back = Workbook::open(&wb.save(FileKind::Xlsx).unwrap(), FileKind::Xlsx, "tables").unwrap();
            for wb in [&wb, &back] {
                assert_eq!((wb.x.tables[0].range, wb.x.tables[0].totals, wb.number_at(0, 1, 8)), ((1, 1, end, 3), stays, Some(7.0)));
                if stays { assert_eq!(wb.number_at(0, 3, 3), Some(7.0)); }
            }
            // The only record there is goes the same way.
            wb.delete_rows_at(0, 2, 1).unwrap();
            assert_eq!((wb.x.tables[i].range, text(&wb, 2, 3).as_str(), text(&wb, 1, 8).as_str()), ((1, 1, end, 3), "", "=SUM(Table1[金额])"));
            // With its header row the table goes.
            wb.delete_rows_at(0, 1, 2).unwrap();
            assert!(wb.x.tables.is_empty());
        }
    }

    #[test]
    fn the_blank_row_of_an_emptied_table_shows_and_several_tables_each_keep_one() {
        // The filter hid the first record.
        let mut wb = data();
        let i = wb.create_table(0, (1, 1, 4, 3), true, "TableStyleMedium2", "Table", "列").unwrap();
        wb.filter_table = Some(wb.x.tables[i].name.clone());
        wb.filter_values(0, Some(HashSet::from(["西".to_string()]))).unwrap();
        assert!(wb.is_hidden(0, true, 2));
        wb.delete_rows_at(0, 2, 3).unwrap();
        assert!(!wb.is_hidden(0, true, 2));
        // One with a header; one without, that starts lower, over its totals.
        let mut wb = data();
        let a = wb.create_table(0, (1, 1, 4, 3), true, "TableStyleMedium2", "Table", "列").unwrap();
        for r in 2..=5 { wb.model.set_user_input(0, r, 5, &if r == 2 { "数".to_string() } else { r.to_string() }).unwrap(); }
        let b = wb.create_table(0, (2, 5, 5, 5), true, "TableStyleMedium2", "Table", "列").unwrap();
        wb.x.tables[b].header = false;
        wb.x.tables[b].range = (3, 5, 5, 5);
        wb.x.tables[b].totals = true;
        wb.model.set_user_input(0, 5, 5, "=SUM(E3:E4)").unwrap();
        wb.delete_rows_at(0, 2, 3).unwrap();
        assert_eq!((wb.x.tables[a].range, wb.x.tables[b].range, wb.x.tables[b].data_rows()), ((1, 1, 3, 3), (3, 5, 4, 5), (3, 3)));
        assert_eq!((wb.model.get_cell_content(0, 4, 5).unwrap().as_str(), wb.number_at(0, 4, 5)), ("=SUM(E3:E3)", Some(0.0)));
        // An array formula that goes on below: refused, and nothing changed.
        let mut wb = data();
        wb.create_table(0, (1, 1, 4, 3), true, "TableStyleMedium2", "Table", "列").unwrap();
        wb.model.set_user_array_formula(0, 3, 6, 1, 4, "=A1:A4").unwrap();
        assert!(wb.delete_rows_at(0, 2, 3).is_err());
        assert_eq!((wb.x.tables[0].range, wb.number_at(0, 2, 3)), ((1, 1, 4, 3), Some(10.0)));
        // One that ends with them goes along.
        let mut wb = data();
        wb.create_table(0, (1, 1, 4, 3), true, "TableStyleMedium2", "Table", "列").unwrap();
        wb.model.set_user_array_formula(0, 2, 6, 1, 3, "=A1:A3").unwrap();
        wb.delete_rows_at(0, 2, 3).unwrap();
        assert_eq!((wb.x.tables[0].range, wb.model.get_cell_content(0, 2, 6).unwrap().as_str()), ((1, 1, 2, 3), ""));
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
