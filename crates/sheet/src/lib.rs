//! A workbook: IronCalc's [`UserModel`] for cells, formulas, styles and
//! undo, plus what the file it came from needs to be written back faithfully
//! (the original OPC package for xlsx, the text encoding and delimiter for
//! csv). Engines and views only talk to [`Workbook`].

mod analysis;
pub mod autofilter;
pub mod charts;
pub mod comments;
pub mod csv;
pub mod drawings;
pub mod ext;
mod compatibility;
mod date_system;
mod detached;
pub mod history;
pub mod names;
mod xls_rules;
mod legacy;
pub mod links;
pub mod pagesetup;
pub mod pivot;
pub mod printing;
pub mod protection;
pub mod outline;
pub mod tables;
pub mod audit;
pub mod whatif;
pub mod scan;
pub mod sparklines;
pub mod slicers;
pub mod panes;
pub mod calcmode;
mod cells;
pub mod pagebreak;
mod preserve;
mod sheets;
pub mod tools;
mod validation;
mod data_validation;
pub mod xls;
mod xls_formula;
mod xls_names;
mod xls_styles;

pub use autofilter::{AutoFilter, Cmp, FilterCol};
pub use charts::{ChartAnchor, ChartMarker, ChartObject, ChartRect};
pub use comments::CellComment;
pub use detached::Detached;
pub use tools::{SortKey, Split};
pub use data_validation::{DataValidation, DvErrorStyle, DvKind, DvOperator, time_serial_input};
pub use ironcalc::base::UserModel;
pub use pagesetup::PageSetup;
pub use ironcalc::base as calc;

/// Editable portion of a classic conditional-formatting rule. Advanced rules
/// remain visible in the manager but are intentionally read-only.
#[derive(Clone, Debug)]
pub struct CfEdit {
    pub index: usize,
    pub range: String,
    pub operator: Option<calc::cf_types::ValueOperator>,
    pub formula: String,
    pub formula2: Option<String>,
    pub format: calc::types::Dxf,
    pub stop_if_true: bool,
}
use pureoffice_opc::{FileKind, Package, ValidatedZip};
use std::collections::{HashMap, HashSet};

/// IronCalc keeps `&'a str` ids for its language tables; ours live forever.
pub const LANG: &str = "en";
pub const LOCALE: &str = "en";
pub const TZ: &str = "Asia/Shanghai";

#[derive(Debug)]
pub enum Error {
    Unsupported(FileKind),
    UnsupportedDateSystem,
    InvalidDateSystem,
    Corrupt(String),
    EditRejected(String),
    Encrypted,
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Error::Unsupported(k) => write!(f, "unsupported spreadsheet format: {}", k.ext()),
            Error::UnsupportedDateSystem => f.write_str("unsupported workbook date system / 不支持的工作簿日期系统"),
            Error::InvalidDateSystem => f.write_str("invalid workbook date-system metadata / 工作簿日期系统元数据无效"),
            Error::Corrupt(e) => write!(f, "damaged spreadsheet: {e}"),
            Error::EditRejected(e) => f.write_str(e),
            Error::Encrypted => write!(f, "the workbook is password protected"),
        }
    }
}

impl std::error::Error for Error {}

/// What a file holds around the cells of its sheets, read while they are set aside.
struct Around {
    filters: HashMap<String, AutoFilter>,
    print: HashMap<String, PageSetup>,
    validations: HashMap<String, Vec<data_validation::DataValidation>>,
    charts: Vec<ChartObject>,
    comments: HashMap<String, Vec<CellComment>>,
    comments_locked: HashSet<String>,
    x: ext::Ext,
}

impl Around {
    fn read(pkg: &Package, model: &UserModel, sheets: &[(String, String)], aside: &cells::Aside) -> Around {
        // Sheet-level <autoFilter>s: IronCalc keeps none, and the
        // preservation splice only copies the original verbatim, so
        // the editable copy lives on the Workbook.
        let mut filters = HashMap::new();
        let mut print = HashMap::new();
        let mut validations = HashMap::new();
        for (name, part) in sheets {
            if let Some(xml) = pkg.text(part) {
                if let Some(f) = autofilter::parse(&xml) {
                    filters.insert(name.clone(), f);
                }
                if let Some(ps) = pagesetup::parse(&xml) {
                    print.insert(name.clone(), ps);
                }
                let rules = data_validation::parse(&xml);
                if !rules.is_empty() {
                    validations.insert(name.clone(), rules);
                }
            }
        }
        let charts = charts::read(pkg);
        let (comments, comments_locked) = comments::read(pkg);
        Around { filters, print, validations, charts, comments, comments_locked, x: ext::read(pkg, model, aside) }
    }

    #[cfg(test)]
    fn assert_same(&self, o: &Around) {
        assert!(self.filters == o.filters && self.print == o.print && self.validations == o.validations && self.comments == o.comments && self.comments_locked == o.comments_locked);
        assert_eq!(format!("{:?}", self.charts), format!("{:?}", o.charts));
        assert_eq!(self.x, o.x);
    }
}

/// How the file was stored, so 保存 writes the same thing back.
#[derive(Clone, Debug)]
pub enum Source {
    New,
    /// The package as read; parts IronCalc does not model are copied from it.
    Ooxml(std::sync::Arc<Package>),
    Text(csv::TextFormat),
    /// Legacy input has no OOXML package; remember unmodeled XLS records for loss reporting.
    Legacy { filters_lost:bool, conditional_lost:bool },
}

pub struct Workbook {
    pub model: UserModel<'static>,
    pub kind: FileKind,
    pub source: Source,
    /// Worksheet `<autoFilter>`s keyed by sheet name (IronCalc keeps none).
    pub filters: HashMap<String, AutoFilter>,
    /// Print settings keyed by sheet name (parsed for the 页面设置 dialog).
    pub print: HashMap<String, PageSetup>,
    /// Sheets whose print settings were edited; only these are rewritten.
    pub print_dirty: HashSet<String>,
    /// Editable data-validation rules keyed by sheet name.
    pub validations: HashMap<String, Vec<data_validation::DataValidation>>,
    /// Sheets whose validation XML is rewritten on save.
    pub validation_dirty: HashSet<String>,
    pub charts: Vec<ChartObject>,
    pub pivots: Vec<pivot::Pivot>,
    /// Cell notes keyed by sheet name (IronCalc writes none).
    pub comments: HashMap<String, Vec<CellComment>>,
    /// Sheets whose comments and VML parts are rewritten on save.
    pub comments_dirty: HashSet<String>,
    /// Sheets with threaded comments: their notes stay read-only.
    pub comments_locked: HashSet<String>,
    /// Opened from a 1904 workbook and converted to the 1900 date system;
    /// the next save says so (cleared by the view once saved).
    pub date1904_converted: bool,
    /// The later features' state (drawings, protection, outline …).
    pub x: ext::Ext,
    /// `x` as read from the file: saving rewrites only what differs.
    pub(crate) x_orig: ext::Ext,
    /// The table whose 筛选 dropdown is open: the filter commands act on
    /// it instead of the sheet's own filter.
    pub filter_table: Option<String>,
}

impl Workbook {
    pub fn new(name: &str) -> Workbook {
        let model = UserModel::new_empty(Box::leak(name.to_string().into_boxed_str()), LOCALE, TZ, LANG).expect("empty workbook");
        Workbook { model, kind: FileKind::Xlsx, source: Source::New, filters: HashMap::new(), print: HashMap::new(), print_dirty: HashSet::new(), validations: HashMap::new(), validation_dirty: HashSet::new(), charts: vec![], pivots: vec![], comments: HashMap::new(), comments_dirty: HashSet::new(), comments_locked: HashSet::new(), date1904_converted: false, x: Default::default(), x_orig: Default::default(), filter_table: None }
    }

    /// Open `bytes` as `kind` (from [`pureoffice_opc::sniff`]).
    pub fn open(bytes: &[u8], kind: FileKind, name: &str) -> Result<Workbook, Error> {
        use FileKind::*;
        match kind {
            Xlsx | Xlsm | Xltx => {
                let input = ValidatedZip::new(bytes).map_err(|e| Error::Corrupt(e.to_string()))?;
                let mut pkg = Package::read_validated(&input).map_err(|e| Error::Corrupt(e.to_string()))?;
                let date1904 = date_system::validate(&pkg)?;
                if date1904 {
                    date_system::clear_flag(&mut pkg)?;
                }
                // IronCalc refuses data table formulas: it gets those sheets without them.
                let fixes: HashMap<String, String> = pkg.main_part().map(|main| preserve::sheet_parts(&pkg, &main).into_iter().filter_map(|(_, part)| pkg.text(&part).and_then(|x| whatif::strip(&x)).map(|x| (part, x))).collect()).unwrap_or_default();
                let sheet = |part: &str| fixes.get(part).map(String::as_bytes).or_else(|| pkg.parts.iter().find(|(n, _)| n == part).map(|(_, b)| b.as_slice()));
                let mut wb = ironcalc::import::load_from_xlsx_parts(input.as_bytes(), &sheet, name, LOCALE, TZ).map_err(|e| Error::Corrupt(e.to_string()))?;
                preserve::restore_border_styles(&pkg, &mut wb)?;
                preserve::restore_cf_styles(&pkg, &mut wb)?;
                preserve::restore_print_name_unions(&pkg, &mut wb)?;
                // Manual calculation shows the results it was saved with, but
                // not those reckoned with 1904 dates.
                let saved = !date1904 && calcmode::keep_saved(&pkg, &mut wb);
                let model = calc::Model::from_workbook(wb, LANG).map_err(Error::Corrupt)?;
                let mut model = UserModel::from_model(model);
                if saved { model.pause_evaluation(); model.evaluate_pending(); } else { model.evaluate(); }
                // Pivots can be read from the cells; what follows is not, and
                // reads the sheets without them.
                let pivots = pivot::read(&pkg,&model);
                let sheets = pkg.main_part().map(|main| preserve::sheet_parts(&pkg, &main)).unwrap_or_default();
                let aside = cells::Aside::take(&mut pkg, &sheets);
                let around = Around::read(&pkg, &model, &sheets, &aside);
                aside.restore(&mut pkg);
                // Every file the tests open: the cells made no difference.
                #[cfg(test)]
                around.assert_same(&Around::read(&pkg, &model, &sheets, &Default::default()));
                let Around { filters, print, validations, charts, comments, comments_locked, mut x } = around;
                let pane_starts = std::mem::take(&mut x.pane_starts);
                let mut workbook=Workbook { model, kind, source: Source::Ooxml(pkg.into()), filters, print, print_dirty: HashSet::new(), validations, validation_dirty: HashSet::new(), charts, pivots, comments, comments_dirty: HashSet::new(), comments_locked, date1904_converted: date1904, x_orig: x.clone(), x, filter_table: None };
                if date1904 {
                    date_system::shift_dates(&mut workbook);
                }
                charts::format_loaded_categories(&mut workbook);
                workbook.restore_splits(pane_starts);
                workbook.sync_calc();
                Ok(workbook)
            }
            Csv | Tsv => {
                let (rows, fmt) = csv::read(bytes, kind == Tsv);
                let mut w = Workbook::new(name);
                w.kind = kind;
                w.fill(0, &rows)?;
                w.source = Source::Text(fmt);
                Ok(w)
            }
            Xls | Xlsb | Ods | Et => {
                let mut w = Workbook::new(name);
                w.source = Source::Legacy {filters_lost:false,conditional_lost:false};
                legacy::read(&mut w, bytes, kind)?;
                w.kind = kind;
                Ok(w)
            }
            EncryptedOoxml => Err(Error::Encrypted),
            k => Err(Error::Unsupported(k)),
        }
    }

    /// Bytes for `kind`. xlsx-family output keeps every part of the source
    /// package IronCalc does not model; csv/tsv writes the first sheet in the
    /// source encoding.
    pub fn save(&self, kind: FileKind) -> Result<Vec<u8>, Error> {
        use FileKind::*;
        for chart in &self.charts { chart.chart.validate().map_err(|error|Error::Corrupt(error.into()))?; }
        if let Some(e)=self.compatibility_report(kind).error() {return Err(Error::Corrupt(e));}
        match kind {
            Xlsx | Xlsm | Xltx => {
                let pkg = self.package(kind, false)?;
                // Every file the tests save: the cells made no difference.
                #[cfg(test)]
                cells::assert_same(&pkg, &self.package(kind, true)?);
                Ok(pkg.write())
            }
            Xls => xls::export(self),
            Csv | Tsv => {
                let fmt = match &self.source {
                    Source::Text(f) => f.clone(),
                    _ => csv::TextFormat::default_for(kind == Tsv),
                };
                Ok(csv::write(&self.rows(0), &fmt))
            }
            k => Err(Error::Unsupported(k)),
        }
    }

    /// The xlsx as it is written. The cells join their sheets at the end, as
    /// each step reads and writes the XML of the sheets, or where one needs
    /// them; `cells_first` (the same result, slower) is for the tests.
    fn package(&self, kind: FileKind, cells_first: bool) -> Result<Package, Error> {
        let synced = self.model_for_file().map_err(Error::Corrupt)?;
        let parts = ironcalc::export::save_xlsx_to_parts(synced.as_ref().unwrap_or(&self.model).get_model()).map_err(|e| Error::Corrupt(e.to_string()))?;
        let (fresh, mut rows) = cells::Rows::of(parts).map_err(|e| Error::Corrupt(e.to_string()))?;
        let mut pkg = match &self.source {
            Source::Ooxml(orig) => preserve::merge(orig, fresh, kind),
            _ => preserve::retype(fresh, kind),
        };
        if cells_first { rows.put_all(&mut pkg); }
        autofilter::apply(&mut pkg, self);
        pagesetup::apply(&mut pkg, self);
        sheets::apply(&mut pkg, self);
        data_validation::apply(&mut pkg, self);
        charts::apply(&mut pkg, self)?;
        ext::apply(&mut pkg, self, &mut rows);
        pivot::apply(&mut pkg, self);
        comments::apply(&mut pkg, self)?;
        preserve::write_border_styles(&mut pkg, &self.model.get_model().workbook)?;
        preserve::write_cf_styles(&mut pkg, &self.model.get_model().workbook)?;
        preserve::write_print_name_unions(&mut pkg, &self.model.get_model().workbook)?;
        rows.finish(&mut pkg)?;
        Ok(pkg)
    }

    /// Put text rows into sheet `sheet` starting at A1. Values go through
    /// [`csv::cell_input`], which keeps `001` and long digit strings as text.
    pub fn fill(&mut self, sheet: u32, rows: &[Vec<String>]) -> Result<(), Error> {
        self.model.pause_evaluation();
        for (r, row) in rows.iter().enumerate() {
            for (c, v) in row.iter().enumerate() {
                if v.is_empty() {
                    continue;
                }
                self.model.set_user_input(sheet, r as i32 + 1, c as i32 + 1, &csv::cell_input(v)).map_err(Error::Corrupt)?;
            }
        }
        self.auto_evaluate();
        Ok(())
    }

    /// The used range of `sheet`: (rows, columns), 1-based maxima; (0, 0) if empty.
    pub fn used(&self, sheet: u32) -> (i32, i32) {
        let Ok(ws) = self.model.get_model().workbook.worksheet(sheet) else { return (0, 0) };
        if ws.sheet_data.is_empty() {
            return (0, 0);
        }
        let d = ws.dimension();
        (d.max_row, d.max_column)
    }

    /// Displayed values of `sheet` as text rows (what csv export writes).
    pub fn rows(&self, sheet: u32) -> Vec<Vec<String>> {
        let (rn, cn) = self.used(sheet);
        (1..=rn).map(|r| (1..=cn).map(|c| self.model.get_formatted_cell_value(sheet, r, c).unwrap_or_default()).collect()).collect()
    }

    pub fn sheet_names(&self) -> Vec<String> {
        self.model.get_worksheets_properties().into_iter().map(|p| p.name).collect()
    }

    /// The name of `sheet` (filters are keyed by it so renames keep them).
    pub fn sheet_name(&self, sheet: u32) -> Option<String> {
        self.sheet_names().get(sheet as usize).cloned()
    }

    /// Print settings of `sheet` (parsed ones, or Excel defaults).
    pub fn page_setup(&self, sheet: u32) -> PageSetup {
        self.sheet_name(sheet).and_then(|n| self.print.get(&n).cloned()).unwrap_or_default()
    }

    /// Set `sheet`'s print settings; `save` rewrites its four elements.
    pub fn set_page_setup(&mut self, sheet: u32, ps: PageSetup) {
        let Some(name) = self.sheet_name(sheet) else { return };
        self.print.insert(name.clone(), ps);
        self.print_dirty.insert(name);
    }

    pub fn rename_sheet(&mut self, sheet: u32, new_name: &str) -> Result<(), String> {
        let Some(old_name) = self.sheet_name(sheet) else { return Err(format!("Invalid worksheet index {sheet}")) };
        if old_name == new_name { return Ok(()) }
        let renamed_charts=charts::renamed_charts(&self.charts,&old_name,new_name).map_err(|e|e.to_string())?;
        self.model.rename_sheet(sheet, new_name)?;
        if let Some(filter) = self.filters.remove(&old_name) { self.filters.insert(new_name.to_string(), filter); }
        if let Some(print) = self.print.remove(&old_name) { self.print.insert(new_name.to_string(), print); }
        if self.print_dirty.remove(&old_name) { self.print_dirty.insert(new_name.to_string()); }
        if let Some(validations) = self.validations.remove(&old_name) { self.validations.insert(new_name.to_string(), validations); }
        self.comments_renamed(&old_name, new_name);
        self.x.renamed(&old_name, new_name);
        self.sync_calc_tables(&[]);
        // Saving matches preserved sheet XML by name: the renamed sheet's rules
        // are written from the model, and a sheet that later takes the old
        // name must not inherit the original rules.
        self.validation_dirty.insert(old_name.clone());
        self.validation_dirty.insert(new_name.to_string());
        let mut validation_renames = vec![];
        for (sheet_name, rules) in &mut self.validations {
            let mut changed = false;
            for rule in rules { changed |= rule.rename_sheet(&old_name, new_name); }
            if changed { validation_renames.push(sheet_name.clone()); }
        }
        self.validation_dirty.extend(validation_renames);
        self.charts=renamed_charts;
        for pivot in &mut self.pivots {
            if pivot.spec.source == old_name { pivot.spec.source = new_name.to_string();if let Some(f)=&mut pivot.foreign {f.dirty=true;} }
            if pivot.spec.target == old_name { pivot.spec.target = new_name.to_string();if let Some(f)=&mut pivot.foreign {f.dirty=true;} }
        }
        Ok(())
    }

    pub fn delete_sheet(&mut self, sheet: u32) -> Result<(), String> {
        let Some(name) = self.sheet_name(sheet) else { return Err(format!("Invalid worksheet index {sheet}")) };
        self.model.delete_sheet(sheet)?;
        self.filters.remove(&name);
        self.print.remove(&name);
        self.print_dirty.remove(&name);
        self.validations.remove(&name);
        self.validation_dirty.insert(name.clone());
        self.comments.remove(&name);
        self.comments_locked.remove(&name);
        self.comments_dirty.insert(name.clone());
        self.charts.retain(|chart| chart.sheet != name);
        self.pivots.retain(|pivot| pivot.spec.source != name && pivot.spec.target != name);
        self.x.deleted(&name);
        Ok(())
    }
}

/// A copied range: the tab-separated text that goes on the system
/// clipboard, IronCalc's own payload (formulas shift, styles travel) used
/// when the same text is pasted back, and the copies selective paste needs
/// (`text` = raw input, `vals` = displayed, `styles` = cell styles).
#[derive(Clone)]
pub struct Clip {
    pub csv: String,
    json: serde_json::Value,
    range: (i32, i32, i32, i32),
    /// Raw input per cell (`=…` formulas) for 选择性粘贴 ▸ 公式.
    pub text: Vec<Vec<String>>,
    /// Displayed values for 选择性粘贴 ▸ 数值.
    pub vals: Vec<Vec<String>>,
    /// Cell styles for 选择性粘贴 ▸ 格式.
    pub styles: Vec<Vec<calc::types::Style>>,
    sheet: u32,
    /// The rectangle `validations` were clipped to: the whole selection,
    /// since rules are sparse ranges, not per-cell data.
    dv_range: (i32, i32, i32, i32),
    validations: Vec<DataValidation>,
}

/// Count, numeric count, sum and average of a selection (status bar).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Stats {
    pub count: usize,
    pub numbers: usize,
    pub sum: f64,
}

impl Workbook {
    /// The selected range as (row1, col1, row2, col2), normalised.
    pub fn selection(&self) -> (i32, i32, i32, i32) {
        let v = self.model.get_selected_view();
        let [a, b, c, d] = v.range;
        (a.min(c), b.min(d), a.max(c), b.max(d))
    }

    /// Select a range with the active cell at (row, col); IronCalc wants the
    /// range set before a cursor outside the old one.
    pub fn select(&mut self, anchor: (i32, i32), cursor: (i32, i32)) {
        let (r1, r2) = (anchor.0.min(cursor.0), anchor.0.max(cursor.0));
        let (c1, c2) = (anchor.1.min(cursor.1), anchor.1.max(cursor.1));
        let _ = self.model.set_selected_range(r1, c1, r2, c2);
        let _ = self.model.set_selected_cell(anchor.0, anchor.1);
        let _ = self.model.set_selected_range(r1, c1, r2, c2);
    }

    pub fn copy(&self) -> Option<Clip> {
        let c = self.model.copy_to_clipboard().ok()?;
        let json = serde_json::to_value(&c).ok()?;
        let sheet = self.model.get_selected_sheet();
        let (r1, c1, sr2, sc2) = self.selection();
        // The selection stays a full column/row (so re-selecting and headers
        // behave), but the clip's cells only materialize the used part —
        // Excel copies a million-row column as its handful of used rows.
        let (ur, uc) = self.used(sheet);
        let (r2, c2) = (sr2.min(ur.max(r1)), sc2.min(uc.max(c1)));
        let range = (r1, c1, r2, c2);
        let m = &self.model;
        let cells = |f: &dyn Fn(i32, i32) -> String| (r1..=r2).map(|r| (c1..=c2).map(|c| f(r, c)).collect::<Vec<_>>()).collect::<Vec<_>>();
        let text = cells(&|r, c| m.get_cell_content(sheet, r, c).unwrap_or_default());
        let vals = cells(&|r, c| m.get_formatted_cell_value(sheet, r, c).unwrap_or_default());
        let styles = (r1..=r2).map(|r| (c1..=c2).map(|c| m.get_cell_style(sheet, r, c).unwrap_or_default()).collect::<Vec<_>>()).collect::<Vec<_>>();
        let dv_range = (r1, c1, sr2, sc2);
        let validations = self.dv_clip(sheet, dv_range);
        Some(Clip { csv: json.get("csv")?.as_str()?.to_string(), json, range, text, vals, styles, sheet, dv_range, validations })
    }

    /// The copied cells for programs that take HTML: a table as they look, or one cell's text.
    /// None for more cells than such a table is any use for.
    pub fn copied_html(&self, clip: &Clip) -> Option<String> {
        use calc::types::{CellType, Color, HorizontalAlignment as H, VerticalAlignment as V};
        use std::fmt::Write;
        let (r1, c1, r2, c2) = clip.range;
        if (r2 - r1 + 1) as i64 * (c2 - c1 + 1) as i64 > 20_000 { return None }
        let m = &self.model;
        let normal = m.get_model().workbook.styles.fonts.first().cloned().unwrap_or_default();
        let merged = m.get_merged_cells(clip.sheet).unwrap_or_default();
        let one = clip.vals.len() == 1 && clip.vals[0].len() == 1;
        let mut out = String::new();
        if !one {
            out.push_str("<table style=\"border-collapse:collapse\"><colgroup>");
            for c in c1..=c2 { let _ = write!(out, "<col width=\"{:.0}\">", m.get_column_width(clip.sheet, c).unwrap_or(100.)); }
            out.push_str("</colgroup>");
        }
        for (r, (vals, styles)) in (r1..).zip(clip.vals.iter().zip(&clip.styles)) {
            if !one { out.push_str("<tr>"); }
            for (c, (val, st)) in (c1..).zip(vals.iter().zip(styles)) {
                let merge = merged.iter().find(|m| (m.row..m.row + m.height).contains(&r) && (m.column..m.column + m.width).contains(&c));
                if merge.is_some_and(|m| (m.row.max(r1), m.column.max(c1)) != (r, c)) { continue }
                let mut css = String::new();
                let mut put = |name: &str, value: &str| { let _ = write!(css, "{name}:{value};"); };
                let color = |c: &Color| Some(m.resolve_color(c)).filter(|s| *c != Color::None && s.starts_with('#')).map(|s| if s.len() == 9 { format!("#{}", &s[3..]) } else { s });
                if st.font.b { put("font-weight", "bold"); }
                if st.font.i { put("font-style", "italic"); }
                if st.font.u || st.font.strike { put("text-decoration", match (st.font.u, st.font.strike) { (true, true) => "underline line-through", (true, _) => "underline", _ => "line-through" }); }
                if st.font.color != normal.color && let Some(c) = color(&st.font.color) { put("color", &c); }
                if st.font.sz != normal.sz { put("font-size", &format!("{}pt", st.font.sz)); }
                if st.font.name != normal.name { put("font-family", &format!("'{}'", st.font.name.replace(['\'', '"', '<', '>', '&', ';'], ""))); }
                if !one {
                    if let Some(c) = color(&st.fill.color) { put("background", &c); }
                    let a = st.alignment.clone().unwrap_or_default();
                    let align = match a.horizontal {
                        H::Center | H::CenterContinuous => "center",
                        H::Right => "right",
                        H::Justify | H::Distributed => "justify",
                        H::General => match m.get_cell_type(clip.sheet, r, c) { Ok(CellType::Number) if !val.is_empty() => "right", Ok(CellType::LogicalValue | CellType::ErrorValue) => "center", _ => "" },
                        _ => "",
                    };
                    if !align.is_empty() { put("text-align", align); }
                    match a.vertical { V::Bottom => put("vertical-align", "bottom"), V::Center | V::Distributed => put("vertical-align", "middle"), _ => {} }
                    if [&st.border.left, &st.border.right, &st.border.top, &st.border.bottom].iter().any(|b| b.is_some()) { put("border", "1px solid"); } else { put("border", "none"); }
                }
                let text = val.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace("\r\n", "\n").replace('\n', "<br>");
                if one { let _ = write!(out, "<span style=\"{css}\">{text}</span>"); continue }
                out.push_str("<td");
                if let Some(m) = merge {
                    let (w, h) = ((m.column + m.width).min(c2 + 1) - c, (m.row + m.height).min(r2 + 1) - r);
                    if w > 1 { let _ = write!(out, " colspan=\"{w}\""); }
                    if h > 1 { let _ = write!(out, " rowspan=\"{h}\""); }
                }
                let _ = write!(out, " style=\"{css}\">{text}</td>");
            }
            if !one { out.push_str("</tr>"); }
        }
        if !one { out.push_str("</table>"); }
        Some(out)
    }

    /// Paste at the selection: our own clip when `text` is what it put on
    /// the clipboard, otherwise `text` as tab/comma separated values. All of
    /// what it writes over must be unlocked, not only the selected cells.
    pub fn paste(&mut self, clip: Option<&Clip>, text: &str, cut: bool) -> Result<(), String> {
        if let Some(c) = clip.filter(|c| c.csv == text) {
            let data: calc::ClipboardData = serde_json::from_value(c.json["data"].clone()).map_err(|e| e.to_string())?;
            let sheet = c.sheet;
            let r: Vec<i32> = c.json["range"].as_array().map(|a| a.iter().filter_map(|v| v.as_i64()).map(|v| v as i32).collect()).unwrap_or_default();
            if r.len() == 4 {
                let target_sheet = self.model.get_selected_sheet();
                let (_, anchor_row, anchor_column) = self.model.get_selected_cell();
                let target = (anchor_row, anchor_column, anchor_row + r[2] - r[0], anchor_column + r[3] - r[1]);
                if !self.range_editable(target_sheet, target) || cut && !self.range_editable(sheet, (r[0], r[1], r[2], r[3])) { return Err(protection::LOCKED.into()) }
                self.model.paste_from_clipboard(sheet, (r[0], r[1], r[2], r[3]), &data, cut)?;
                self.dv_paste(target_sheet, sheet, c.dv_range, (anchor_row, anchor_column), &c.validations, cut);
                return Ok(());
            }
        }
        let (r1, c1, r2, c2) = self.selection();
        let area = calc::expressions::types::Area { sheet: self.model.get_selected_sheet(), row: r1, column: c1, width: c2 - c1 + 1, height: r2 - r1 + 1 };
        let (h, w) = calc::csv_size(text);
        if h > 0 && !self.range_editable(area.sheet, (r1, c1, r1 + h - 1, c1 + w - 1)) { return Err(protection::LOCKED.into()) }
        self.model.paste_csv_string(&area, text)
    }

    /// Selective paste of our own clip at the selection anchor. `rows` are
    /// the clip's `text` (raw input: formulas re-parse as `=…`, relative
    /// references shifted by the copy→paste offset like a normal paste) or
    /// `vals` (displayed); `styles` alone writes only the copied styles.
    pub fn paste_part(&mut self, clip: &Clip, rows: Option<&Vec<Vec<String>>>, styles: bool) -> Result<(), String> {
        let sheet = self.model.get_selected_sheet();
        let (ar, ac, ar2, ac2) = self.selection();
        // Styles fill a larger selection too.
        let (br, bc) = (ar + clip.range.2 - clip.range.0, ac + clip.range.3 - clip.range.1);
        if !self.range_editable(sheet, if styles { (ar, ac, br.max(ar2), bc.max(ac2)) } else { (ar, ac, br, bc) }) { return Err(protection::LOCKED.into()) }
        if let Some(rows) = rows {
            let (dr, dc) = (ar - clip.range.0, ac - clip.range.1);
            let rows: Vec<Vec<String>> = if dr == 0 && dc == 0 {
                rows.clone()
            } else {
                rows.iter().map(|r| r.iter().map(|c| shift_formula(c, dr, dc)).collect()).collect()
            };
            let fmt = csv::TextFormat::default_for(true);
            let tsv = String::from_utf8_lossy(&csv::write(&rows, &fmt)).into_owned();
            let (h, w) = (clip.range.2 - clip.range.0 + 1, clip.range.3 - clip.range.1 + 1);
            let area = calc::expressions::types::Area { sheet, row: ar, column: ac, width: w, height: h };
            self.model.paste_csv_string(&area, &tsv)?;
        }
        if styles {
            // on_paste_styles re-selects the pasted area; restore after.
            let (r1, c1, r2, c2) = self.selection();
            let (_, fr, fc) = self.model.get_selected_cell();
            self.model.on_paste_styles(&clip.styles)?;
            self.select((fr, fc), (if fr == r1 { r2 } else { r1 }, if fc == c1 { c2 } else { c1 }));
        }
        Ok(())
    }

    /// 格式刷 source: the selection's cell styles, a whole row/column cut to
    /// the used part (at least one cell).
    pub fn pick_styles(&self) -> Vec<Vec<calc::types::Style>> {
        let sheet = self.model.get_selected_sheet();
        let (r1, c1, r2, c2) = self.selection();
        let (ur, uc) = self.used(sheet);
        let (r2, c2) = (r2.min(ur.max(r1)), c2.min(uc.max(c1)));
        (r1..=r2).map(|r| (c1..=c2).map(|c| self.model.get_cell_style(sheet, r, c).unwrap_or_default()).collect()).collect()
    }

    /// 格式刷 target: tile `styles` over the selection — a smaller selection
    /// grows to the source's size, a whole row/column stops at the used part —
    /// and select the painted rectangle.
    pub fn brush(&mut self, styles: &[Vec<calc::types::Style>]) -> Result<(), String> {
        let (h, w) = (styles.len() as i32, styles.first().map_or(0, |r| r.len()) as i32);
        if h == 0 || w == 0 { return Ok(()) }
        let sheet = self.model.get_selected_sheet();
        let (r1, c1, r2, c2) = self.selection();
        let (ur, uc) = self.used(sheet);
        let r2 = if r2 >= 1_048_576 { ur.max(r1 + h - 1) } else { r2.max(r1 + h - 1) }.min(1_048_576);
        let c2 = if c2 >= 16_384 { uc.max(c1 + w - 1) } else { c2.max(c1 + w - 1) }.min(16_384);
        self.select((r1, c1), (r2, c2));
        self.model.on_paste_styles(styles)?;
        self.select((r1, c1), (r2, c2));
        Ok(())
    }

    /// The selection as an IronCalc area.
    pub fn area(&self) -> calc::expressions::types::Area {
        let (r1, c1, r2, c2) = self.selection();
        calc::expressions::types::Area { sheet: self.model.get_selected_sheet(), row: r1, column: c1, width: c2 - c1 + 1, height: r2 - r1 + 1 }
    }
}

/// Which edges of the selection a border command draws (边框 menu).
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Edges {
    All,
    Outer,
    Inner,
    Top,
    Bottom,
    Left,
    Right,
    None,
}

impl Workbook {
    /// Draw `edges` of the selection with `style` (thin / medium / thick /
    /// double) in `color` (#RRGGBB).
    pub fn border(&mut self, edges: Edges, style: &str, color: &str) -> Result<(), String> {
        let ty = match edges {
            Edges::All => "All",
            Edges::Outer => "Outer",
            Edges::Inner => "Inner",
            Edges::Top => "Top",
            Edges::Bottom => "Bottom",
            Edges::Left => "Left",
            Edges::Right => "Right",
            Edges::None => "None",
        };
        let item = serde_json::json!({ "style": style, "color": color });
        let ba: calc::BorderArea = serde_json::from_value(serde_json::json!({ "item": item, "type": ty })).map_err(|e| e.to_string())?;
        let a = self.area();
        self.model.set_area_with_border(&a, &ba)
    }

    /// Set the font of every selected cell (IronCalc has no style path for
    /// the name, so the styles are pasted back).
    pub fn set_font_name(&mut self, name: &str) -> Result<(), String> {
        let (r1, c1, r2, c2) = self.selection();
        let (ur, uc) = self.used(self.model.get_selected_sheet());
        let (r2, c2) = (r2.min(ur.max(r1)), c2.min(uc.max(c1)));
        let sheet = self.model.get_selected_sheet();
        let styles: Vec<Vec<calc::types::Style>> = (r1..=r2)
            .map(|r| {
                (c1..=c2)
                    .map(|c| {
                        let mut st = self.model.get_cell_style(sheet, r, c).unwrap_or_default();
                        st.font.name = name.to_string();
                        st
                    })
                    .collect()
            })
            .collect();
        self.model.on_paste_styles(&styles)
    }

    /// Replace `needle` with `with` in every constant cell of the sheet
    /// (formulas are left alone); returns how many cells changed.
    pub fn replace_all(&mut self, needle: &str, with: &str) -> usize {
        if needle.is_empty() {
            return 0;
        }
        let sheet = self.model.get_selected_sheet();
        let (rows, cols) = self.used(sheet);
        let mut found = vec![];
        for r in 1..=rows {
            for c in 1..=cols {
                let v = self.model.get_cell_content(sheet, r, c).unwrap_or_default();
                if !v.starts_with('=') && v.contains(needle) {
                    found.push((r, c, v.replace(needle, with)));
                }
            }
        }
        if found.is_empty() {
            return 0;
        }
        self.evaluate_once(|w| found.iter().filter(|(r, c, v)| w.model.set_user_input(sheet, *r, *c, v).is_ok()).count())
    }

    /// 按所选单元格值筛选: hide the rows under the column's header whose
    /// value differs from the active cell's. Returns the rows hidden.
    pub fn filter_by_active(&mut self) -> Result<usize, String> {
        let sheet = self.model.get_selected_sheet();
        let (_, r0, c0) = self.model.get_selected_cell();
        let want = self.model.get_formatted_cell_value(sheet, r0, c0)?;
        let (rows, _) = self.used(sheet);
        // The header: the first non-empty cell of the column.
        let head = (1..=rows).find(|&r| self.model.get_formatted_cell_value(sheet, r, c0).is_ok_and(|v| !v.is_empty())).unwrap_or(1);
        let mut hidden = 0;
        for r in head + 1..=rows {
            if self.model.get_formatted_cell_value(sheet, r, c0)? != want {
                self.set_hidden(sheet, true, r, r, true)?;
                hidden += 1;
            }
        }
        Ok(hidden)
    }

    /// 清除筛选: show every row of the used range again but those in folded groups.
    pub fn clear_filter(&mut self) -> Result<(), String> {
        let sheet = self.model.get_selected_sheet();
        let (rows, _) = self.used(sheet);
        let folded = self.outline(sheet).folds(true);
        let hidden: Vec<i32> = (1..=rows).filter(|&r| self.is_hidden(sheet, true, r) && !folded.iter().any(|g| g.contains(r))).collect();
        for r in hidden {
            self.model.set_rows_hidden(sheet, r, r, false)?;
        }
        Ok(())
    }

    /// Fill-handle drag: extend the current selection to `(row, col)`,
    /// series-filling numbers/dates or copying plain values (IronCalc's
    /// auto_fill). Returns the filled bounds (r1, c1, r2, c2); `Ok(None)`
    /// when the drag stays inside the selection. Like Excel a diagonal drag
    /// fills the whole rectangle: first rows, then the (now taller) columns.
    pub fn fill_to(&mut self, row: i32, col: i32) -> Result<Option<(i32, i32, i32, i32)>, String> {
        use calc::expressions::types::Area;
        let sheet = self.model.get_selected_sheet();
        let (r1, c1, r2, c2) = self.selection();
        let dr = if row > r2 { row - r2 } else if row < r1 { r1 - row } else { 0 };
        let dc = if col > c2 { col - c2 } else if col < c1 { c1 - col } else { 0 };
        if dr == 0 && dc == 0 {
            return Ok(None);
        }
        if dr > 0 {
            let area = Area { sheet, row: r1, column: c1, width: c2 - c1 + 1, height: r2 - r1 + 1 };
            self.model.auto_fill_rows(&area, row)?;
        }
        if dc > 0 {
            let (ra, rb) = (r1.min(row), r2.max(row));
            let area = Area { sheet, row: ra, column: c1, width: c2 - c1 + 1, height: rb - ra + 1 };
            self.model.auto_fill_columns(&area, col)?;
        }
        Ok(Some((r1.min(row), c1.min(col), r2.max(row), c2.max(col))))
    }

    /// The sheet's conditional-formatting rules (priority order).
    pub fn cf_list(&self, sheet: u32) -> Vec<calc::cf_types::ConditionalFormattingView> {
        self.model.get_conditional_formatting_list(sheet).unwrap_or_default()
    }

    /// Add a CF rule over the current selection; the range is sqref text.
    pub fn cf_add(&mut self, rule: calc::cf_types::CfRuleInput) -> Result<(), String> {
        let (r1, c1, r2, c2) = self.selection();
        let sheet = self.model.get_selected_sheet();
        let rule=self.validate_cf_input(rule,sheet)?;
        let range = if (r1, c1) == (r2, c2) {
            format!("{}{}", column_name(c1), r1)
        } else {
            format!("{}{}:{}{}", column_name(c1), r1, column_name(c2), r2)
        };
        self.model.add_conditional_formatting(sheet, &range, rule)
    }

    pub fn cf_edit(&self, sheet:u32, index:usize) -> Result<CfEdit,String> {
        let view=self.cf_list(sheet).into_iter().find(|v|v.index==index).ok_or("Conditional formatting rule not found")?;
        let format=self.model.get_dxf_for_conditional_formatting(sheet,index as u32).map_err(|e|e.to_string())?.ok_or("This rule has no editable differential format")?;
        match view.cf_rule {
            calc::cf_types::CfRule::CellIs {operator,formula,formula2,stop_if_true,..}=>Ok(CfEdit {index,range:view.range,operator:Some(operator),formula:validation::cf_display_value(formula),formula2:formula2.map(validation::cf_display_value),format,stop_if_true}),
            calc::cf_types::CfRule::Formula {formula,stop_if_true,..}=>Ok(CfEdit {index,range:view.range,operator:None,formula,formula2:None,format,stop_if_true}),
            _=>Err("This conditional-format rule is read-only in the manager".into()),
        }
    }

    pub fn cf_update(&mut self,sheet:u32,index:usize,range:&str,edit:CfEdit)->Result<(),String> {
        if edit.index!=index {return Err("Conditional formatting rule changed; reopen the manager".into());}
        let rule=if let Some(operator)=edit.operator {calc::cf_types::CfRuleInput::CellIs {operator,formula:edit.formula,formula2:edit.formula2,format:edit.format,stop_if_true:edit.stop_if_true}} else {calc::cf_types::CfRuleInput::Formula {formula:edit.formula,format:edit.format,stop_if_true:edit.stop_if_true}};
        let rule=self.validate_cf_input(rule,sheet)?;
        let mut check=UserModel::from_bytes(&self.model.to_bytes(),LANG)?;check.update_conditional_formatting(sheet,index as u32,range,rule.clone())?;
        self.evaluate_once(|w|w.model.update_conditional_formatting(sheet,index as u32,range,rule))
    }

    pub fn cf_delete(&mut self,sheet:u32,index:usize)->Result<(),String> {self.evaluate_once(|w|w.model.delete_conditional_formatting(sheet,index as u32))}
    pub fn cf_move_up(&mut self,sheet:u32,index:usize)->Result<(),String> {self.evaluate_once(|w|w.model.raise_conditional_formatting_priority(sheet,index as u32))}
    pub fn cf_move_down(&mut self,sheet:u32,index:usize)->Result<(),String> {self.evaluate_once(|w|w.model.lower_conditional_formatting_priority(sheet,index as u32))}

    /// Delete every CF rule of `sheet` whose range touches the selection.
    pub fn cf_clear(&mut self) -> usize {
        let sheet = self.model.get_selected_sheet();
        let (r1, c1, r2, c2) = self.selection();
        let mut done = vec![];
        for cf in self.cf_list(sheet) {
            if cf.range.split_whitespace().any(|sq| {
                autofilter::ref_range(sq).is_some_and(|(a, b, c, d)| a <= r2 && c >= r1 && b <= c2 && d >= c1)
            }) {
                done.push(cf.index as u32);
            }
        }
        done.sort_unstable_by(|a, b| b.cmp(a));
        if !done.is_empty() {
            self.evaluate_once(|w| for i in &done { let _ = w.model.delete_conditional_formatting(sheet, *i); });
        }
        done.len()
    }
}

/// A `Dxf` with just a solid background (and optional font color): the
/// preset formats conditional-formatting rules paint.
pub fn fill_style(rgb: Option<&str>, font_rgb: Option<&str>) -> calc::types::Dxf {
    calc::types::Dxf {
        font: font_rgb.map(|c| calc::types::DxfFont { color: calc::types::Color::Rgb(c.to_string()), ..Default::default() }),
        fill: rgb.map(|c| calc::types::Fill { color: calc::types::Color::Rgb(c.to_string()) }),
        ..Default::default()
    }
}

/// `A`, `B`, … `Z`, `AA` for 1-based column numbers.
pub fn column_name(mut c: i32) -> String {
    let mut s = vec![];
    while c > 0 {
        let m = (c - 1) % 26;
        s.push(b'A' + m as u8);
        c = (c - 1) / 26;
    }
    s.reverse();
    String::from_utf8(s).unwrap_or_default()
}

/// Past the bracket matching the `[` at `i` of a formula: a structured
/// reference's columns (`[[#This Row],[A1]]`, `'` escaping the next character)
/// or an external workbook (`[1]`). The end when it never closes.
pub(crate) fn bracket_end(b: &[u8], mut i: usize) -> usize {
    let mut depth = 0;
    while i < b.len() {
        match b[i] { b'\'' => i += 1, b'[' => depth += 1, b']' => depth -= 1, _ => {} }
        i += 1;
        if depth == 0 { break }
    }
    i.min(b.len())
}

/// Shift every relative A1 reference in a `=…` formula by (dr, dc), as a
/// copy-paste does. `$` anchors pin that axis; a ref moved off the grid
/// becomes `#REF!`. Strings ("…"), quoted sheet names ('…') and booleans
/// (`TRUE`/`FALSE`) are left alone, and so are the tables and columns of
/// structured references (`Table1[A1]`).
pub fn shift_formula(s: &str, dr: i32, dc: i32) -> String {
    if !s.starts_with('=') {
        return s.to_string();
    }
    const MAX_C: i32 = 16384;
    const MAX_R: i32 = 1_048_576;
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(s.len() + 8);
    let (mut i, mut in_str, mut in_quote) = (0, false, false);
    let is_ident = |c: u8| c.is_ascii_alphanumeric() || c == b'.' || c == b'_' || c == b'$';
    while i < b.len() {
        let c = b[i];
        if in_str {
            out.push(c);
            // "" escapes a quote inside a string.
            if c == b'"' {
                in_str = b.get(i + 1) == Some(&b'"');
                if in_str {
                    out.push(b'"');
                    i += 1;
                }
            }
            i += 1;
            continue;
        }
        if in_quote {
            out.push(c);
            if c == b'\'' {
                in_quote = b.get(i + 1) == Some(&b'\'');
                if in_quote {
                    out.push(b'\'');
                    i += 1;
                }
            }
            i += 1;
            continue;
        }
        match c {
            b'[' => {
                let end = bracket_end(b, i);
                out.extend_from_slice(&b[i..end]);
                i = end;
            }
            b'"' => {
                in_str = true;
                out.push(c);
                i += 1;
            }
            b'\'' => {
                in_quote = true;
                out.push(c);
                i += 1;
            }
            // A ref candidate: [$] A..XFD [$] digits, not preceded by an
            // identifier char (so `SUM(` and `LOG10` stay text) and not a
            // function name itself.
            b'A'..=b'Z' | b'a'..=b'z' | b'$' => {
                let prev = if i == 0 { 0 } else { b[i - 1] };
                if is_ident(prev) || prev == b']' {
                    out.push(c);
                    i += 1;
                    continue;
                }
                let mut j = i;
                let abs_c = b[j] == b'$';
                if abs_c {
                    j += 1;
                }
                let cs = j;
                while j < b.len() && b[j].is_ascii_alphabetic() {
                    j += 1;
                }
                let n_letters = j - cs;
                let abs_r = j < b.len() && b[j] == b'$';
                if abs_r {
                    j += 1;
                }
                let rs = j;
                while j < b.len() && b[j].is_ascii_digit() {
                    j += 1;
                }
                let n_digits = j - rs;
                // column letters go beyond Z (AA..XFD) so cap 3; 1..=MAX_C;
                // a row number; not immediately followed by ident char or (
                // (function call like `SUM(`); not a boolean/defined name.
                let txt = &s[i..j];
                let is_ref = (1..=3).contains(&n_letters)
                    && n_digits >= 1
                    && b.get(j).is_none_or(|&n| !is_ident(n) && n != b'(' && n != b'[')
                    && !txt.eq_ignore_ascii_case("true")
                    && !txt.eq_ignore_ascii_case("false");
                if !is_ref {
                    out.push(c);
                    i += 1;
                    continue;
                }
                let (col_txt, row_txt) = (&s[cs..cs + n_letters], &s[rs..rs + n_digits]);
                let mut col = 0i32;
                for &l in col_txt.as_bytes() {
                    col = col * 26 + (l.to_ascii_uppercase() - b'A') as i32 + 1;
                }
                if col > MAX_C || row_txt.parse::<i32>().is_ok_and(|r| r > MAX_R) {
                    out.push(c);
                    i += 1;
                    continue;
                }
                let mut row: i32 = row_txt.parse().unwrap_or(0);
                let mut col2 = col;
                if !abs_r {
                    row += dr;
                }
                if !abs_c {
                    col2 += dc;
                }
                if !(1..=MAX_R).contains(&row) || !(1..=MAX_C).contains(&col2) {
                    out.extend_from_slice(b"#REF!");
                } else {
                    if abs_c {
                        out.push(b'$');
                    }
                    out.extend_from_slice(column_name(col2).as_bytes());
                    if abs_r {
                        out.push(b'$');
                    }
                    out.extend_from_slice(row.to_string().as_bytes());
                }
                i = j;
            }
            _ => {
                out.push(c);
                i += 1;
            }
        }
    }
    String::from_utf8(out).unwrap_or_else(|_| s.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn error_display_distinguishes_rejected_edits_from_corruption() {
        assert_eq!(Error::EditRejected("Unsafe chart edit".into()).to_string(),"Unsafe chart edit");
        assert_eq!(Error::EditRejected(String::new()).to_string(),"");
        assert_eq!(Error::Corrupt("Invalid chart XML".into()).to_string(),"damaged spreadsheet: Invalid chart XML");
    }

    fn end_of_central_directory(bytes: &[u8]) -> usize {
        bytes.windows(4).rposition(|w| w == b"PK\x05\x06").unwrap()
    }

    fn entry_data_offset(bytes: &[u8], name: &[u8]) -> usize {
        let eocd = end_of_central_directory(bytes);
        let mut pos = u32::from_le_bytes(bytes[eocd + 16..eocd + 20].try_into().unwrap()) as usize;
        let count = u16::from_le_bytes(bytes[eocd + 10..eocd + 12].try_into().unwrap());
        for _ in 0..count {
            assert_eq!(&bytes[pos..pos + 4], b"PK\x01\x02");
            let name_len = u16::from_le_bytes(bytes[pos + 28..pos + 30].try_into().unwrap()) as usize;
            let extra_len = u16::from_le_bytes(bytes[pos + 30..pos + 32].try_into().unwrap()) as usize;
            let comment_len = u16::from_le_bytes(bytes[pos + 32..pos + 34].try_into().unwrap()) as usize;
            if &bytes[pos + 46..pos + 46 + name_len] == name {
                let local = u32::from_le_bytes(bytes[pos + 42..pos + 46].try_into().unwrap()) as usize;
                let local_name_len = u16::from_le_bytes(bytes[local + 26..local + 28].try_into().unwrap()) as usize;
                let local_extra_len = u16::from_le_bytes(bytes[local + 28..local + 30].try_into().unwrap()) as usize;
                return local + 30 + local_name_len + local_extra_len;
            }
            pos += 46 + name_len + extra_len + comment_len;
        }
        panic!("missing ZIP entry {}", String::from_utf8_lossy(name));
    }

    fn with_comment(mut bytes: Vec<u8>, comment: &[u8]) -> Vec<u8> {
        let eocd = end_of_central_directory(&bytes);
        bytes[eocd + 20..eocd + 22].copy_from_slice(&(comment.len() as u16).to_le_bytes());
        bytes.extend_from_slice(comment);
        bytes
    }

    fn with_ambiguous_eocd(bytes: Vec<u8>) -> Vec<u8> {
        let mut fake = [0u8; 22];
        fake[..4].copy_from_slice(b"PK\x05\x06");
        with_comment(bytes, &fake)
    }

    #[test]
    fn format_painter_tiles_styles_and_grows_small_targets() {
        let mut w = Workbook::new("brush");
        w.fill(0, &[vec!["a".into(), "b".into()], vec!["1".into(), "2".into()]]).unwrap();
        w.select((1, 1), (1, 1));
        w.model.update_range_style(&w.area(), "font.b", "true").unwrap();
        w.select((1, 2), (1, 2));
        w.model.update_range_style(&w.area(), "fill.color", "#FFFF00").unwrap();
        w.select((1, 1), (1, 2));
        let styles = w.pick_styles();
        assert_eq!((styles.len(), styles[0].len()), (1, 2));
        // A single target cell grows to the 1×2 source.
        w.select((3, 1), (3, 1));
        w.brush(&styles).unwrap();
        assert_eq!(w.selection(), (3, 1, 3, 2));
        assert!(w.model.get_cell_style(0, 3, 1).unwrap().font.b);
        assert_eq!(w.model.get_cell_style(0, 3, 2).unwrap().fill, w.model.get_cell_style(0, 1, 2).unwrap().fill);
        assert_ne!(w.model.get_cell_style(0, 3, 2).unwrap().fill, w.model.get_cell_style(0, 3, 1).unwrap().fill);
        // A larger target tiles; values stay.
        w.select((5, 1), (6, 4));
        w.brush(&styles).unwrap();
        assert!(w.model.get_cell_style(0, 6, 3).unwrap().font.b && !w.model.get_cell_style(0, 6, 4).unwrap().font.b);
        // A whole column stops at the used part.
        w.select((1, 3), (1_048_576, 3));
        w.brush(&[vec![w.model.get_cell_style(0, 1, 1).unwrap()]]).unwrap();
        assert_eq!(w.selection(), (1, 3, 6, 3));
        assert_eq!(w.model.get_formatted_cell_value(0, 2, 1).unwrap(), "1");
        w.model.undo().unwrap();
        assert!(!w.model.get_cell_style(0, 2, 3).unwrap().font.b);
    }

    #[test]
    fn columns() {
        assert_eq!(column_name(1), "A");
        assert_eq!(column_name(26), "Z");
        assert_eq!(column_name(27), "AA");
        assert_eq!(column_name(16384), "XFD");
    }

    #[test]
    fn formulas_evaluate_and_survive_xlsx() {
        let mut w = Workbook::new("t");
        w.model.set_user_input(0, 1, 1, "2").unwrap();
        w.model.set_user_input(0, 2, 1, "3").unwrap();
        w.model.set_user_input(0, 3, 1, "=SUM(A1:A2)").unwrap();
        w.model.evaluate();
        assert_eq!(w.model.get_formatted_cell_value(0, 3, 1).unwrap(), "5");
        let bytes = w.save(FileKind::Xlsx).unwrap();
        assert_eq!(pureoffice_opc::sniff(&bytes, "xlsx"), FileKind::Xlsx);
        let r = Workbook::open(&bytes, FileKind::Xlsx, "t").unwrap();
        assert_eq!(r.model.get_cell_content(0, 3, 1).unwrap(), "=SUM(A1:A2)");
        assert_eq!(r.model.get_formatted_cell_value(0, 3, 1).unwrap(), "5");
    }

    #[test]
    fn xlsx_comment_is_canonicalized_for_both_readers_without_mutating_source() {
        let mut source = Workbook::new("zip-preflight");
        source.model.set_user_input(0, 1, 1, "42").unwrap();
        let original = source.save(FileKind::Xlsx).unwrap();
        let bytes = with_comment(original, b"comment PK\x05\x06 incomplete signature");
        let before = bytes.clone();

        let opened = Workbook::open(&bytes, FileKind::Xlsx, "zip-preflight").unwrap();
        assert_eq!(opened.model.get_cell_content(0, 1, 1).unwrap(), "42");
        assert_eq!(bytes, before);
    }

    #[test]
    fn xlsx_open_rejects_ambiguous_trailing_and_corrupt_archives() {
        let mut source = Workbook::new("zip-reject");
        source.model.set_user_input(0, 1, 1, "42").unwrap();
        let valid = source.save(FileKind::Xlsx).unwrap();

        let ambiguous = with_ambiguous_eocd(valid.clone());
        let before = ambiguous.clone();
        assert!(Workbook::open(&ambiguous, FileKind::Xlsx, "zip-reject").is_err());
        assert_eq!(ambiguous, before);

        let mut trailing = valid.clone();
        trailing.extend_from_slice(b"trailing");
        let before = trailing.clone();
        assert!(Workbook::open(&trailing, FileKind::Xlsx, "zip-reject").is_err());
        assert_eq!(trailing, before);

        let mut corrupt = valid;
        let offset = entry_data_offset(&corrupt, b"xl/worksheets/sheet1.xml");
        corrupt[offset] ^= 0xff;
        let before = corrupt.clone();
        assert!(Workbook::open(&corrupt, FileKind::Xlsx, "zip-reject").is_err());
        assert_eq!(corrupt, before);
    }

    #[test]
    fn excel_1900_serials_and_formula_survive_xlsx_xls_and_history_restore() {
        fn set_date_format(workbook: &mut Workbook, row: i32, column: i32) {
            let mut area = workbook.area();
            area.sheet = 0;
            area.row = row;
            area.column = column;
            area.width = 1;
            area.height = 1;
            workbook.model.update_range_style(&area, "num_fmt", "yyyy-mm-dd").unwrap();
        }
        fn assert_cells(workbook: &Workbook) {
            for (row, expected, display) in [(1, 0.0, "1900-01-00"), (2, 1.0, "1900-01-01"), (3, 59.0, "1900-02-28"), (4, 60.0, "1900-02-29"), (5, 61.0, "1900-03-01"), (6, 1.0, "1900-01-01"), (7, 60.0, "1900-02-29"), (8, 60.0, "1900-02-29"), (9, 29.0, "29"), (10, 2.0, "2"), (11, 1900.0, "1900")] {
                assert_eq!(workbook.model.get_model().get_cell_value_by_index(0, row, 1), Ok(crate::calc::cell::CellValue::Number(expected)));
                assert_eq!(workbook.model.get_formatted_cell_value(0, row, 1).unwrap(), display);
            }
            assert_eq!(workbook.model.get_cell_content(0, 6, 1).unwrap(), "=DATE(1900,1,1)");
            assert_eq!(workbook.model.get_cell_content(0, 7, 1).unwrap(), "=DATE(1900,2,29)");
            assert_eq!(workbook.model.get_cell_content(0, 8, 1).unwrap(), "=DATE(1900,3,0)");
            assert_eq!(workbook.model.get_cell_content(0, 9, 1).unwrap(), "=DAY(A4)");
            assert_eq!(workbook.model.get_cell_content(0, 10, 1).unwrap(), "=MONTH(A4)");
            assert_eq!(workbook.model.get_cell_content(0, 11, 1).unwrap(), "=YEAR(A4)");
        }

        let mut workbook = Workbook::new("excel-1900-serials");
        workbook.model.set_user_input(0, 1, 1, "0").unwrap();
        for (row, value) in [(1, "0"), (2, "1"), (3, "59"), (4, "60"), (5, "61"), (6, "=DATE(1900,1,1)"), (7, "=DATE(1900,2,29)"), (8, "=DATE(1900,3,0)"), (9, "=DAY(A4)"), (10, "=MONTH(A4)"), (11, "=YEAR(A4)")] { workbook.model.set_user_input(0, row, 1, value).unwrap(); }
        for row in 1..=8 { set_date_format(&mut workbook, row, 1); }
        workbook.model.evaluate();
        assert_cells(&workbook);

        let first_save = workbook.save(FileKind::Xlsx).unwrap();
        let first_read = Workbook::open(&first_save, FileKind::Xlsx, "first.xlsx").unwrap();
        let second_save = first_read.save(FileKind::Xlsx).unwrap();
        let second_read = Workbook::open(&second_save, FileKind::Xlsx, "second.xlsx").unwrap();
        assert_cells(&second_read);

        let xls = second_read.save(FileKind::Xls).unwrap();
        let mut imported_xls = Workbook::open(&xls, FileKind::Xls, "serials.xls").unwrap();
        assert_cells(&imported_xls);
        let mut history = history::WorkbookHistory::new(&imported_xls);
        imported_xls.model.set_user_input(0, 1, 1, "99").unwrap();
        imported_xls.model.evaluate();
        assert!(history.record(&imported_xls));
        history.undo(&mut imported_xls).unwrap();
        assert_cells(&imported_xls);
    }

    #[test]
    fn conditional_format_manager_edit_delete_reorder_history_and_roundtrip() {
        let mut w=Workbook::new("cf-manager");w.model.set_user_input(0,1,1,"5").unwrap();w.model.set_user_input(0,2,1,"9").unwrap();w.select((1,1),(2,1));
        w.cf_add(calc::cf_types::CfRuleInput::CellIs {operator:calc::cf_types::ValueOperator::GreaterThan,formula:"3".into(),formula2:None,format:fill_style(Some("#FF0000"),Some("#FFFFFF")),stop_if_true:false}).unwrap();
        w.select((1,1),(2,2));w.cf_add(calc::cf_types::CfRuleInput::Formula {formula:"$A1>0".into(),format:fill_style(Some("#00FF00"),None),stop_if_true:true}).unwrap();
        let mut history=history::WorkbookHistory::new(&w);let list=w.cf_list(0);assert_eq!(list.len(),2);let first=list[0].index;let before=w.model.to_bytes();let mut edit=w.cf_edit(0,first).unwrap();edit.formula="7".into();edit.stop_if_true=true;edit.format=fill_style(Some("#0000FF"),Some("#FFFFFF"));let range=edit.range.clone();w.cf_update(0,first,&range,edit).unwrap();assert!(history.record(&w));assert_eq!(w.cf_edit(0,first).unwrap().formula,"7");
        let invalid=w.model.to_bytes();let mut bad=w.cf_edit(0,first).unwrap();bad.formula="(".into();assert!(w.cf_update(0,first,"bad!range",bad).is_err());assert_eq!(w.model.to_bytes(),invalid);
        let invalid=w.model.to_bytes();let mut bad=w.cf_edit(0,first).unwrap();bad.formula="(".into();let good_range=bad.range.clone();assert!(w.cf_update(0,first,&good_range,bad).is_err());assert_eq!(w.model.to_bytes(),invalid);
        w.cf_move_down(0,first).unwrap();assert!(history.record(&w));w.cf_move_up(0,first).unwrap();assert!(history.record(&w));w.cf_delete(0,first).unwrap();assert!(history.record(&w));assert_eq!(w.cf_list(0).len(),1);history.undo(&mut w).unwrap();assert_eq!(w.cf_list(0).len(),2);history.redo(&mut w).unwrap();assert_eq!(w.cf_list(0).len(),1);assert_ne!(before,w.model.to_bytes());
        let xlsx=w.save(FileKind::Xlsx).unwrap();assert_eq!(Workbook::open(&xlsx,FileKind::Xlsx,"cf-manager").unwrap().cf_list(0).len(),1);let xls=w.save(FileKind::Xls).unwrap();assert_eq!(Workbook::open(&xls,FileKind::Xls,"cf-manager").unwrap().cf_list(0).len(),1);
    }

    #[test]
    fn xltx_template_copy_retypes_as_xlsx() {
        let mut template = Package::read(&Workbook::new("Template").save(FileKind::Xlsx).unwrap()).unwrap();
        let main = template.main_part().unwrap();
        template.content_types.overrides.insert(main.clone(), "application/vnd.openxmlformats-officedocument.spreadsheetml.template.main+xml".into());
        let template_bytes = template.write();
        let kind = pureoffice_opc::sniff(&template_bytes, "xlsx");
        assert_eq!(kind, FileKind::Xltx);

        let mut workbook = Workbook::open(&template_bytes, kind, "Template.xltx").unwrap();
        workbook.kind = FileKind::Xlsx;
        let copy = workbook.save(FileKind::Xlsx).unwrap();
        let copy_package = Package::read(&copy).unwrap();
        assert_eq!(copy_package.main_part().as_deref(), Some(main.as_str()));
        assert_eq!(copy_package.content_type(&main), Some("application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml"));
        assert_eq!(pureoffice_opc::sniff(&copy, "xltx"), FileKind::Xlsx);
        assert_eq!(Workbook::open(&copy, FileKind::Xlsx, "Template.xlsx").unwrap().kind, FileKind::Xlsx);
    }

    #[test]
    fn copy_paste_shifts_formulas_and_stats() {
        let mut w = Workbook::new("c");
        for (r, v) in ["1", "2", "=A1+A2"].iter().enumerate() {
            w.model.set_user_input(0, r as i32 + 1, 1, v).unwrap();
        }
        w.select((3, 1), (3, 1));
        let clip = w.copy().unwrap();
        w.select((3, 2), (3, 2));
        w.paste(Some(&clip), &clip.csv, false).unwrap();
        assert_eq!(w.model.get_cell_content(0, 3, 2).unwrap(), "=B1+B2");
        w.select((1, 1), (3, 1));
        assert_eq!(w.stats(), Stats { count: 3, numbers: 3, sum: 6. });
        w.select((5, 1), (5, 1));
        w.paste(None, "x\t7\ny\t8", false).unwrap();
        assert_eq!(w.model.get_formatted_cell_value(0, 6, 2).unwrap(), "8");
    }

    #[test]
    fn borders_fonts_find_filter_survive_xlsx() {
        let mut w = Workbook::new("b");
        w.fill(0, &[vec!["城市".into(), "销量".into()], vec!["北京".into(), "3".into()], vec!["上海".into(), "5".into()], vec!["北京".into(), "7".into()]]).unwrap();
        w.select((1, 1), (4, 2));
        w.border(Edges::All, "thin", "#000000").unwrap();
        w.set_font_name("黑体").unwrap();
        w.select((1, 1), (1, 2));
        w.border(Edges::Bottom, "thick", "#C00000").unwrap();
        let st = w.model.get_cell_style(0, 1, 1).unwrap();
        assert!(st.border.bottom.is_some_and(|b| b.style == calc::types::BorderStyle::Thick));
        assert_eq!(st.font.name, "黑体");
        let r = Workbook::open(&w.save(FileKind::Xlsx).unwrap(), FileKind::Xlsx, "b").unwrap();
        let st = r.model.get_cell_style(0, 3, 2).unwrap();
        assert!(st.border.left.is_some() && st.border.top.is_some(), "{:?}", st.border);
        assert_eq!(st.font.name, "黑体");
        // 查找 wraps from the active cell; 替换 skips formulas.
        w.select((2, 1), (2, 1));
        assert_eq!(w.find("北京"), Some((4, 1)));
        assert_eq!(w.replace_all("北京", "北京市"), 2);
        assert_eq!(w.model.get_cell_content(0, 4, 1).unwrap(), "北京市");
        // 筛选 by 上海 hides the other two data rows, not the header.
        w.select((3, 1), (3, 1));
        assert_eq!(w.filter_by_active().unwrap(), 2);
        assert!(w.model.get_model().is_row_hidden(0, 2).unwrap() && !w.model.get_model().is_row_hidden(0, 1).unwrap());
        w.clear_filter().unwrap();
        assert!(!w.model.get_model().is_row_hidden(0, 4).unwrap());
    }

    #[test]
    fn xlsm_keeps_its_content_type() {
        let w = Workbook::new("m");
        let bytes = w.save(FileKind::Xlsm).unwrap();
        assert_eq!(pureoffice_opc::sniff(&bytes, "xlsm"), FileKind::Xlsm);
    }

    #[test]
    fn fill_handle_series_copy_and_up() {
        let mut w = Workbook::new("h");
        w.model.set_user_input(0, 1, 1, "1").unwrap();
        w.model.set_user_input(0, 2, 1, "2").unwrap();
        // Drag down over a 2-cell series: 3, 4.
        w.select((1, 1), (2, 1));
        assert_eq!(w.fill_to(4, 1).unwrap(), Some((1, 1, 4, 1)));
        w.model.evaluate();
        assert_eq!(w.model.get_formatted_cell_value(0, 4, 1).unwrap(), "4");
        // One cell drags sideways as a copy of its content.
        w.select((1, 2), (1, 2));
        w.model.set_user_input(0, 1, 2, "x").unwrap();
        assert_eq!(w.fill_to(1, 4).unwrap(), Some((1, 2, 1, 4)));
        assert_eq!(w.model.get_cell_content(0, 1, 4).unwrap(), "x");
        // Up-drag from a series extends it backwards.
        w.select((3, 1), (4, 1));
        assert_eq!(w.fill_to(1, 1).unwrap(), Some((1, 1, 4, 1)));
        // A drag that never leaves the selection fills nothing.
        w.select((2, 2), (3, 3));
        assert_eq!(w.fill_to(2, 3).unwrap(), None);
        // Diagonal: fills the whole rectangle (rows first, then the taller
        // columns), not just the dominant axis. One-row source copies down;
        // each row then series-fills (1,10) → (19,28).
        let mut w = Workbook::new("d");
        w.model.set_user_input(0, 1, 1, "1").unwrap();
        w.model.set_user_input(0, 1, 2, "10").unwrap();
        w.select((1, 1), (1, 2));
        assert_eq!(w.fill_to(3, 4).unwrap(), Some((1, 1, 3, 4)));
        w.model.evaluate();
        assert_eq!(w.model.get_formatted_cell_value(0, 3, 1).unwrap(), "1");
        assert_eq!(w.model.get_formatted_cell_value(0, 3, 4).unwrap(), "28");
        assert_eq!(w.model.get_formatted_cell_value(0, 1, 4).unwrap(), "28");
    }

    #[test]
    fn paste_parts() {
        let mut w = Workbook::new("p");
        w.model.set_user_input(0, 1, 1, "5").unwrap();
        w.model.set_user_input(0, 1, 2, "=A1*2").unwrap();
        w.model.evaluate();
        w.select((1, 1), (1, 2));
        let clip = w.copy().unwrap();
        // Values only: the formatted "10", not the formula.
        w.select((3, 1), (3, 1));
        w.paste_part(&clip, Some(&clip.vals), false).unwrap();
        assert_eq!(w.model.get_formatted_cell_value(0, 3, 2).unwrap(), "10");
        assert_eq!(w.model.get_cell_content(0, 3, 2).unwrap(), "10");
        // Formulas only: the =… text re-parses with relative refs shifted by
        // the copy→paste delta (A1 in B1→B5 keeps pointing at the A column
        // four rows up: A5).
        w.select((5, 1), (5, 1));
        w.paste_part(&clip, Some(&clip.text), false).unwrap();
        assert_eq!(w.model.get_cell_content(0, 5, 2).unwrap(), "=A5*2");
        w.model.evaluate();
        assert_eq!(w.model.get_formatted_cell_value(0, 5, 2).unwrap(), "10");
        // Styles only: B1's font lands on C7 without touching its value.
        w.model.set_user_input(0, 7, 3, "keep").unwrap();
        w.select((1, 1), (1, 2));
        w.set_font_name("黑体").unwrap();
        let clip2 = w.copy().unwrap();
        w.select((7, 3), (7, 3));
        w.paste_part(&clip2, None, true).unwrap();
        assert_eq!(w.model.get_cell_content(0, 7, 3).unwrap(), "keep");
        assert_eq!(w.model.get_cell_style(0, 7, 3).unwrap().font.name, "黑体");
        // on_paste_styles reselects; ours restores the target cell.
        assert_eq!(w.selection(), (7, 3, 7, 3));
    }

    #[test]
    fn cf_iconset_and_formula_survive_xlsx() {
        use calc::cf_types::{CfRule, CfRuleInput, Cfvo, IconThreshold, icon_set_icons};
        let mut w = Workbook::new("cf");
        w.model.set_user_input(0, 1, 1, "10").unwrap();
        w.model.set_user_input(0, 2, 1, "50").unwrap();
        w.model.set_user_input(0, 3, 1, "90").unwrap();
        // Icon set at percent thirds over A1:A3.
        w.select((1, 1), (3, 1));
        let thresholds: Vec<IconThreshold> = icon_set_icons("3TrafficLights1").unwrap().into_iter().enumerate().map(|(i, (icon, color))| IconThreshold { icon, cfvo: Cfvo::Percent(i as f64 * 33.), color, is_strict: true }).collect();
        w.cf_add(CfRuleInput::IconSet { thresholds, show_value: true }).unwrap();
        // Formula rule on B1:B3.
        w.select((1, 2), (3, 2));
        w.cf_add(CfRuleInput::Formula { formula: "MOD(ROW(),2)=0".to_string(), format: fill_style(Some("#FFEB9C"), None), stop_if_true: false }).unwrap();
        w.model.evaluate();
        // Icon decorates A3 (top third).
        let ext = w.model.get_extended_cell_style(0, 3, 1).unwrap();
        assert!(ext.icon.is_some());
        // Formula rule tints B2 (even row) but not B1.
        assert_ne!(w.model.get_extended_cell_style(0, 2, 2).unwrap().style.fill.color, calc::types::Color::None);
        assert_eq!(w.model.get_extended_cell_style(0, 1, 2).unwrap().style.fill.color, calc::types::Color::None);
        // Round-trip keeps both rules.
        let bytes = w.save(FileKind::Xlsx).unwrap();
        let w2 = Workbook::open(&bytes, FileKind::Xlsx, "cf").unwrap();
        let rules = w2.cf_list(0);
        assert!(rules.iter().any(|c| matches!(c.cf_rule, CfRule::IconSet { .. })), "iconSet lost: {:?}", rules.iter().map(|c| &c.range).collect::<Vec<_>>());
        assert!(rules.iter().any(|c| matches!(c.cf_rule, CfRule::Formula { .. })));
    }

    #[test]
    fn copied_cells_as_html() {
        let mut w = Workbook::open(b"a\tx & y\n1.5\t", pureoffice_opc::FileKind::Tsv, "d").unwrap();
        let area = |row, column, width, height| calc::expressions::types::Area { sheet: 0, row, column, width, height };
        w.model.update_range_style(&area(1, 1, 1, 1), "font.b", "true").unwrap();
        w.model.update_range_style(&area(1, 1, 1, 1), "fill.color", "#FFFF00").unwrap();
        w.model.merge_cells(&area(1, 2, 1, 2)).unwrap();
        w.select((1, 1), (2, 2));
        let html = w.copied_html(&w.copy().unwrap()).unwrap();
        let cells: Vec<&str> = html.split("<td").skip(1).collect();
        assert_eq!(cells.len(), 3, "{html}");
        assert!(cells[0].contains("font-weight:bold;") && cells[0].contains("background:#FFFF00;") && cells[0].ends_with(">a</td>"), "{html}");
        assert!(cells[1].starts_with(" rowspan=\"2\"") && cells[1].contains(">x &amp; y</td>"), "{html}");
        assert!(cells[2].contains("text-align:right;") && cells[2].contains(">1.5</td>"), "{html}");
        // One cell is its text.
        w.select((1, 1), (1, 1));
        assert_eq!(w.copied_html(&w.copy().unwrap()).unwrap(), "<span style=\"font-weight:bold;\">a</span>");
    }

    #[test]
    fn merge_unmerge_survives_xlsx() {
        use calc::expressions::types::Area;
        let mut w = Workbook::new("m");
        w.model.set_user_input(0, 1, 1, "top").unwrap();
        let a = Area { sheet: 0, row: 1, column: 1, width: 3, height: 2 };
        w.model.merge_cells_center(&a).unwrap();
        assert_eq!(w.model.get_merged_cells(0).unwrap().len(), 1);
        let m = &w.model.get_merged_cells(0).unwrap()[0];
        assert_eq!((m.row, m.column, m.width, m.height), (1, 1, 3, 2));
        // Round-trip through xlsx.
        let bytes = w.save(FileKind::Xlsx).unwrap();
        let mut w2 = Workbook::open(&bytes, FileKind::Xlsx, "m").unwrap();
        let ms = w2.model.get_merged_cells(0).unwrap();
        assert_eq!(ms.len(), 1);
        assert_eq!((ms[0].row, ms[0].column, ms[0].width, ms[0].height), (1, 1, 3, 2));
        assert_eq!(w2.model.get_cell_content(0, 1, 1).unwrap(), "top");
        // 拆分: unmerge keeps the anchor's content.
        w2.model.unmerge_cells(&a).unwrap();
        assert!(w2.model.get_merged_cells(0).unwrap().is_empty());
        assert_eq!(w2.model.get_cell_content(0, 1, 1).unwrap(), "top");
    }

    #[test]
    fn shift_formula_refs() {
        // Relative refs move; $ pins the axis; strings/sheet quotes/functions
        // are untouched; out-of-range becomes #REF!.
        assert_eq!(shift_formula("=A1*2", 4, 0), "=A5*2");
        assert_eq!(shift_formula("=SUM(A1:B2)", 0, 2), "=SUM(C1:D2)");
        assert_eq!(shift_formula("=$A$1+$B2+C$3", 1, 1), "=$A$1+$B3+D$3");
        assert_eq!(shift_formula("=Sheet2!A1+'my s'!B2", 1, 0), "=Sheet2!A2+'my s'!B3");
        assert_eq!(shift_formula("=\"a1\"&A1", 1, 0), "=\"a1\"&A2");
        assert_eq!(shift_formula("=IF(A1=\"是\",1,0)+'数据 表'!B2", 1, 1), "=IF(B2=\"是\",1,0)+'数据 表'!C3");
        assert_eq!(shift_formula("=A1", -1, 0), "=#REF!");
        assert_eq!(shift_formula("=LOG10(2)", 1, 1), "=LOG10(2)");
        assert_eq!(shift_formula("x=A1", 1, 1), "x=A1");
        assert_eq!(shift_formula("=TRUE+A1", 1, 1), "=TRUE+B2");
        assert_eq!(shift_formula("=A1:A1048575", 1, 0), "=A2:A1048576");
        assert_eq!(shift_formula("=A1048576", 1, 0), "=#REF!");
        // Structured references keep their table and columns, whatever they are called.
        assert_eq!(shift_formula("=SUM(Table1[A1])+A1", 1, 0), "=SUM(Table1[A1])+A2");
        assert_eq!(shift_formula("=SUM(T1[[#This Row],[Q1]:[Q4]])*B2+T1[B2]", 1, 1), "=SUM(T1[[#This Row],[Q1]:[Q4]])*C3+T1[B2]");
        assert_eq!(shift_formula("=T1[a'[b']]+A1+T1[[x'']]+A1+T1[\"]&A1", 1, 0), "=T1[a'[b']]+A2+T1[[x'']]+A2+T1[\"]&A2");
        assert_eq!(shift_formula("=[1]Sheet1!A1+'[b.xlsx]A1'!A1+[@A1]", 1, 0), "=[1]Sheet1!A2+'[b.xlsx]A1'!A2+[@A1]");
        assert_eq!(shift_formula("=A1+T1[A1", 1, 0), "=A2+T1[A1");
    }

    #[test]
    fn conditional_formats_apply_clear_and_survive_xlsx() {
        use calc::cf_types::{CfRuleInput, Cfvo, ColorScaleThreshold, ValueOperator};
        let mut w = Workbook::new("cf");
        w.fill(0, &[vec!["1".into()], vec!["5".into()], vec!["9".into()]]).unwrap();
        // cellIs >4 → the two big cells get the preset's light red fill.
        w.select((1, 1), (3, 1));
        w.cf_add(CfRuleInput::CellIs { operator: ValueOperator::GreaterThan, formula: "4".into(), formula2: None, format: fill_style(Some("#FFC7CE"), Some("#9C0006")), stop_if_true: false }).unwrap();
        w.model.evaluate();
        let hi = w.model.get_extended_cell_style(0, 2, 1).unwrap();
        assert_eq!(w.model.resolve_color(&hi.style.fill.color), "#FFC7CE");
        assert_eq!(w.model.resolve_color(&w.model.get_extended_cell_style(0, 1, 1).unwrap().style.fill.color), "");
        // Color scale gives the top cell its max color.
        w.cf_add(CfRuleInput::ColorScale { thresholds: vec![
            ColorScaleThreshold { cfvo: Cfvo::Min, color: calc::types::Color::Rgb("#63BE7B".into()) },
            ColorScaleThreshold { cfvo: Cfvo::Max, color: calc::types::Color::Rgb("#F8696B".into()) },
        ] }).unwrap();
        w.model.evaluate();
        assert_eq!(w.cf_list(0).len(), 2);
        assert!(w.model.get_extended_cell_style(0, 3, 1).unwrap().data_bar.is_none());
        // The scale outranks the earlier rule's fill on cells both cover.
        let top = w.model.get_extended_cell_style(0, 3, 1).unwrap();
        assert_eq!(w.model.resolve_color(&top.style.fill.color), "#F8696B");
        // The rules round-trip through xlsx and still apply after open.
        let bytes = w.save(FileKind::Xlsx).unwrap();
        let r = Workbook::open(&bytes, FileKind::Xlsx, "cf").unwrap();
        assert_eq!(r.cf_list(0).len(), 2);
        let hi = r.model.get_extended_cell_style(0, 3, 1).unwrap();
        assert_eq!(r.model.resolve_color(&hi.style.fill.color), "#F8696B");
        // cf_clear drops every rule touching the selection.
        let mut r = r;
        r.select((2, 1), (3, 1));
        assert_eq!(r.cf_clear(), 2);
        assert!(r.cf_list(0).is_empty());
    }
}
