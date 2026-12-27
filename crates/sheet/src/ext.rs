//! State of the later 表格 features that IronCalc's types have no room for
//! (its structs are built by the xlsx importer with literals, so they can't
//! grow fields). One value on the [`Workbook`](crate::Workbook): undo
//! snapshots copy it whole, sheet renames/deletes/copies go through here,
//! and saving compares it with what was read to leave untouched XML alone.

use crate::drawings::Drawing;
use std::collections::HashMap;

/// Per-sheet extras, keyed by sheet name.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SheetExt {
    /// 页眉 / 页脚.
    pub hf: crate::printing::HeaderFooter,
    /// Manual 分页符: rows / columns that start a new page.
    pub row_breaks: Vec<i32>,
    pub col_breaks: Vec<i32>,
    /// 锁定 / 隐藏 overrides of the default (locked, formula shown); later
    /// rectangles win.
    pub locks: Vec<(crate::printing::Rect, crate::protection::CellLock)>,
    /// 保护工作表.
    pub protection: Option<crate::protection::SheetProtection>,
    /// 分组 / 分级显示.
    pub outline: crate::outline::Outline,
    /// 显示公式.
    pub show_formulas: bool,
    /// 模拟运算表.
    pub data_tables: Vec<crate::whatif::DataTable>,
    /// The in-place 高级筛选 in effect (not saved).
    pub adv_filter: Option<crate::whatif::AdvFilter>,
    /// What 高级筛选 last copied onto this sheet (not saved).
    pub adv_copy: Option<crate::whatif::AdvCopy>,
    /// 拆分窗口.
    pub split: Option<crate::panes::Split>,
    /// 分页预览 / 页面布局 view.
    pub view: crate::pagebreak::ViewMode,
}

/// Workbook-level extras.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct BookExt {
    /// 保护工作簿.
    pub protection: Option<crate::protection::BookProtection>,
    /// 计算选项.
    pub calc: crate::calcmode::CalcPr,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Ext {
    /// 图片 and 形状 of every sheet.
    pub drawings: Vec<Drawing>,
    /// 表格 (套用表格格式) of every sheet.
    pub tables: Vec<crate::tables::Table>,
    /// 迷你图 groups of every sheet.
    pub sparklines: Vec<crate::sparklines::SparkGroup>,
    /// 切片器 of tables.
    pub slicers: Vec<crate::slicers::Slicer>,
    pub sheets: HashMap<String, SheetExt>,
    pub book: BookExt,
    /// First row and column of the main pane by split sheet, until opening scrolls there.
    pub(crate) pane_starts: Vec<(u32, (i32, i32))>,
}

impl Ext {
    pub fn sheet(&self, name: &str) -> SheetExt { self.sheets.get(name).cloned().unwrap_or_default() }
    pub fn sheet_mut(&mut self, name: &str) -> &mut SheetExt { self.sheets.entry(name.to_string()).or_default() }

    pub(crate) fn renamed(&mut self, old: &str, new: &str) {
        if let Some(s) = self.sheets.remove(old) { self.sheets.insert(new.to_string(), s); }
        for d in self.drawings.iter_mut().filter(|d| d.sheet == old) { d.sheet = new.to_string(); }
        for t in self.tables.iter_mut().filter(|t| t.sheet == old) { t.sheet = new.to_string(); }
        for g in self.sparklines.iter_mut() {
            if g.sheet == old { g.sheet = new.to_string(); }
            // Sparklines anywhere may draw from the renamed sheet.
            for l in &mut g.lines { if let Some(d) = crate::data_validation::renamed_sheet_references(&l.data, old, new) { l.data = d; } }
        }
        for s in self.slicers.iter_mut().filter(|s| s.sheet == old) { s.sheet = new.to_string(); }
    }

    pub(crate) fn deleted(&mut self, name: &str) {
        self.sheets.remove(name);
        self.drawings.retain(|d| d.sheet != name);
        self.tables.retain(|t| t.sheet != name);
        self.sparklines.retain(|g| g.sheet != name);
        let tables: Vec<String> = self.tables.iter().map(|t| t.name.clone()).collect();
        self.slicers.retain(|s| s.sheet != name && tables.contains(&s.table));
    }

    pub(crate) fn copied(&mut self, from: &str, to: &str) {
        if let Some(s) = self.sheets.get(from).cloned() { self.sheets.insert(to.to_string(), s); }
        // With the anchor each was read from: what isn't modelled (a crop, effects, links) goes along.
        let copies: Vec<Drawing> = self.drawings.iter().filter(|d| d.sheet == from).map(|d| Drawing { sheet: to.to_string(), ..d.clone() }).collect();
        self.drawings.extend(copies);
        // Copied tables need workbook-unique names.
        let copies: Vec<crate::tables::Table> = self.tables.iter().filter(|t| t.sheet == from).cloned().collect();
        for mut t in copies {
            let base = t.name.clone();
            t.name = (2..).map(|i| format!("{base}_{i}")).find(|n| !self.tables.iter().any(|o| o.name.eq_ignore_ascii_case(n))).unwrap_or(base);
            (t.sheet, t.part, t.id) = (to.to_string(), None, 0);
            self.tables.push(t);
        }
        // The copy's sparklines draw from the copy where they drew from their own sheet.
        let copies: Vec<crate::sparklines::SparkGroup> = self.sparklines.iter().filter(|g| g.sheet == from).map(|g| {
            let mut g = crate::sparklines::SparkGroup { sheet: to.to_string(), ..g.clone() };
            for l in &mut g.lines { if let Some(d) = crate::data_validation::renamed_sheet_references(&l.data, from, to) { l.data = d; } }
            g
        }).collect();
        self.sparklines.extend(copies);
    }

    /// Rough size for the undo budget (picture bytes are shared, not copied).
    pub(crate) fn cost(&self) -> usize { format!("{:?}", self.sheets).len() + self.drawings.len() * 256 }
}

/// What [`Workbook::open`](crate::Workbook::open) reads for these features.
pub(crate) fn read(pkg: &pureoffice_opc::Package, model: &crate::UserModel, aside: &crate::cells::Aside) -> Ext {
    let sheets: Vec<String> = model.get_worksheets_properties().into_iter().map(|p| p.name).collect();
    let mut x = Ext { drawings: crate::drawings::read(pkg), ..Default::default() };
    if let Some(main) = pkg.main_part() {
        for (name, part) in crate::preserve::sheet_parts(pkg, &main) {
            let Some(xml) = pkg.text(&part) else { continue };
            let mut s = SheetExt::default();
            crate::printing::read_sheet(&xml, &mut s);
            crate::outline::read_sheet(&xml, &mut s);
            s.show_formulas = crate::audit::read_sheet(&xml);
            s.data_tables = crate::whatif::read_sheet(&xml);
            if let Some(i) = sheets.iter().position(|n| *n == name) && let Some((split, main)) = crate::panes::read_sheet(&xml, model, i as u32) {
                s.split = Some(split);
                x.pane_starts.push((i as u32, main));
            }
            s.view = crate::pagebreak::read_sheet(&xml);
            if s != SheetExt::default() { x.sheets.insert(name, s); }
        }
    }
    crate::protection::read(pkg, aside, &mut x);
    crate::tables::read(pkg, &mut x);
    crate::sparklines::read(pkg, &mut x);
    crate::slicers::read(pkg, &mut x);
    crate::calcmode::read(pkg, &mut x);
    x
}

/// Saving: after the charts, which share the drawing parts. `rows` has the
/// cells of the sheets, for those that need them.
pub(crate) fn apply(pkg: &mut pureoffice_opc::Package, wb: &crate::Workbook, rows: &mut crate::cells::Rows) {
    crate::drawings::apply(pkg, wb);
    crate::printing::apply(pkg, wb);
    crate::protection::apply(pkg, wb, rows);
    crate::outline::apply(pkg, wb, rows);
    crate::tables::apply(pkg, wb);
    crate::audit::apply(pkg, wb);
    crate::whatif::apply(pkg, wb, rows);
    crate::sparklines::apply(pkg, wb);
    crate::slicers::apply(pkg, wb);
    crate::panes::apply(pkg, wb);
    crate::pagebreak::apply(pkg, wb);
    crate::calcmode::apply(pkg, wb);
}

/// 兼容性检查: what a non-xlsx target drops.
pub(crate) fn compat(wb: &crate::Workbook, kind: pureoffice_opc::FileKind, r: &mut pureoffice_opc::compatibility::Report) {
    use pureoffice_opc::FileKind::*;
    if matches!(kind, Xlsx | Xlsm | Xltx) { return }
    let names = wb.sheet_names();
    let hf = names.iter().any(|n| { let s = wb.x.sheet(n); !s.hf.is_empty() || !s.row_breaks.is_empty() || !s.col_breaks.is_empty() });
    if hf { r.add("sheet.print-layout", "页眉页脚和手动分页符不能写入目标格式；保存后将丢失", "Headers, footers and manual page breaks cannot be written to the destination format and will be lost", false); }
    if wb.x.book.protection.is_some() || wb.x.sheets.values().any(|s| s.protection.is_some() || !s.locks.is_empty()) { r.add("sheet.protection", "工作表保护、单元格锁定和工作簿保护不能写入目标格式；保存后将丢失", "Sheet protection, cell locks and workbook protection cannot be written to the destination format and will be lost", false); }
    if wb.x.sheets.values().any(|s| !s.outline.is_empty()) { r.add("sheet.outline", "分组和分级显示不能写入目标格式；保存后将丢失（隐藏的行列仍保持隐藏）", "Groups and outlines cannot be written to the destination format and will be lost (hidden rows and columns stay hidden)", false); }
    if wb.calc_mode() != crate::calcmode::CalcMode::Auto { r.add("sheet.calc-mode", "手动计算设置不能写入目标格式；保存后将恢复为自动计算", "The manual calculation setting cannot be written to the destination format; it will be automatic after saving", false); }
    if !wb.x.slicers.is_empty() { r.add("sheet.slicers", "切片器不能写入目标格式，将会丢失（筛选结果保留）", "Slicers cannot be written to the destination format and will be lost (the filtered rows stay)", false); }
    if !wb.x.sparklines.is_empty() { r.add("sheet.sparklines", "迷你图不能写入目标格式，将会丢失", "Sparklines cannot be written to the destination format and will be lost", false); }
    if wb.has_data_tables() { r.add("sheet.data-table", "模拟运算表不能写入目标格式；结果保留为数值，不再随输入更新", "Data tables cannot be written to the destination format; the results stay as values and no longer follow their inputs", false); }
    if !wb.x.tables.is_empty() { r.add("sheet.tables", "表格（套用表格格式、筛选按钮和汇总行设置）不能写入目标格式；数据保留，表格样式将丢失", "Tables (their style, filter buttons and totals settings) cannot be written to the destination format; the data stays, the table formatting is lost", false); }
    if !wb.x.drawings.is_empty() { r.add("sheet.drawings", "图片和形状不能写入目标格式；保存后将丢失", "Pictures and shapes cannot be written to the destination format and will be lost", false); }
}

impl crate::Workbook {
    /// Rows (`rows`) or columns inserted (`insert`) or deleted: `count` of
    /// them at 1-based `at` on `sheet`. Everything anchored to cells follows.
    pub fn x_adjust(&mut self, sheet: u32, rows: bool, at: i32, count: i32, insert: bool) {
        let Some(name) = self.sheet_name(sheet) else { return };
        let n = if insert { count } else { -count };
        self.drawings_shift(&name, rows, at, n);
        self.charts_shift(&name, crate::data_validation::Shift { rows, at, count, insert });
        let s = self.x.sheet_mut(&name);
        let list = if rows { &mut s.row_breaks } else { &mut s.col_breaks };
        for b in list.iter_mut() { if *b >= at { *b = if n > 0 { *b + n } else { (*b + n).max(at) } } }
        list.retain(|&b| b > 1);
        list.dedup();
        s.shift_locks(rows, at, n);
        let opened = s.outline.shift(rows, at, n);
        crate::whatif::shift(&mut s.data_tables, rows, at, n);
        if let Some(f) = &mut s.adv_filter { f.shift(rows, at, n); }
        self.tables_shift(sheet, rows, at, n);
        self.filter_shift(sheet, rows, at, n);
        self.sparklines_shift(sheet, rows, at, n);
        for (a, b) in opened { let _ = self.refresh_hidden(sheet, rows, a, b); }
    }
}
