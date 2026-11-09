//! A workbook: IronCalc's [`UserModel`] for cells, formulas, styles and
//! undo, plus what the file it came from needs to be written back faithfully
//! (the original OPC package for xlsx, the text encoding and delimiter for
//! csv). Engines and views only talk to [`Workbook`].

pub mod csv;
mod legacy;
mod preserve;
pub mod xls;
mod xls_formula;

pub use ironcalc::base::UserModel;
pub use ironcalc::base as calc;
use pureoffice_opc::{FileKind, Package};

/// IronCalc keeps `&'a str` ids for its language tables; ours live forever.
pub const LANG: &str = "en";
pub const LOCALE: &str = "en";
pub const TZ: &str = "Asia/Shanghai";

#[derive(Debug)]
pub enum Error {
    Unsupported(FileKind),
    Corrupt(String),
    Encrypted,
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Error::Unsupported(k) => write!(f, "unsupported spreadsheet format: {}", k.ext()),
            Error::Corrupt(e) => write!(f, "damaged spreadsheet: {e}"),
            Error::Encrypted => write!(f, "the workbook is password protected"),
        }
    }
}

impl std::error::Error for Error {}

/// How the file was stored, so 保存 writes the same thing back.
#[derive(Clone, Debug)]
pub enum Source {
    New,
    /// The package as read; parts IronCalc does not model are copied from it.
    Ooxml(Package),
    Text(csv::TextFormat),
    /// Read-only legacy input (xls/xlsb/ods/et): saved as xlsx.
    Legacy,
}

pub struct Workbook {
    pub model: UserModel<'static>,
    pub kind: FileKind,
    pub source: Source,
}

impl Workbook {
    pub fn new(name: &str) -> Workbook {
        let model = UserModel::new_empty(Box::leak(name.to_string().into_boxed_str()), LOCALE, TZ, LANG).expect("empty workbook");
        Workbook { model, kind: FileKind::Xlsx, source: Source::New }
    }

    /// Open `bytes` as `kind` (from [`pureoffice_opc::sniff`]).
    pub fn open(bytes: &[u8], kind: FileKind, name: &str) -> Result<Workbook, Error> {
        use FileKind::*;
        match kind {
            Xlsx | Xlsm | Xltx => {
                let pkg = Package::read(bytes).map_err(|e| Error::Corrupt(e.to_string()))?;
                let wb = ironcalc::import::load_from_xlsx_bytes(bytes, name, LOCALE, TZ).map_err(|e| Error::Corrupt(e.to_string()))?;
                let model = calc::Model::from_workbook(wb, LANG).map_err(Error::Corrupt)?;
                let mut model = UserModel::from_model(model);
                model.evaluate();
                Ok(Workbook { model, kind, source: Source::Ooxml(pkg) })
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
                legacy::read(&mut w, bytes, kind)?;
                w.kind = kind;
                w.source = Source::Legacy;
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
        match kind {
            Xlsx | Xlsm | Xltx => {
                let fresh = ironcalc::export::save_xlsx_to_writer(self.model.get_model(), std::io::Cursor::new(vec![])).map_err(|e| Error::Corrupt(e.to_string()))?.into_inner();
                match &self.source {
                    Source::Ooxml(orig) => Ok(preserve::merge(orig, &fresh, kind).write()),
                    _ => Ok(preserve::retype(&fresh, kind).write()),
                }
            }
            Xls => Ok(xls::export(self)),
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
        self.model.resume_evaluation();
        self.model.evaluate();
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
}

/// A copied range: the tab-separated text that goes on the system
/// clipboard, and IronCalc's own payload (formulas shift, styles travel)
/// used when the same text is pasted back.
#[derive(Clone)]
pub struct Clip {
    pub csv: String,
    json: serde_json::Value,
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
        Some(Clip { csv: json.get("csv")?.as_str()?.to_string(), json })
    }

    /// Paste at the selection: our own clip when `text` is what it put on
    /// the clipboard, otherwise `text` as tab/comma separated values.
    pub fn paste(&mut self, clip: Option<&Clip>, text: &str, cut: bool) -> Result<(), String> {
        if let Some(c) = clip.filter(|c| c.csv == text) {
            let data: calc::ClipboardData = serde_json::from_value(c.json["data"].clone()).map_err(|e| e.to_string())?;
            let sheet = c.json["sheet"].as_u64().unwrap_or(0) as u32;
            let r: Vec<i32> = c.json["range"].as_array().map(|a| a.iter().filter_map(|v| v.as_i64()).map(|v| v as i32).collect()).unwrap_or_default();
            if r.len() == 4 {
                return self.model.paste_from_clipboard(sheet, (r[0], r[1], r[2], r[3]), &data, cut);
            }
        }
        let (r1, c1, r2, c2) = self.selection();
        let area = calc::expressions::types::Area { sheet: self.model.get_selected_sheet(), row: r1, column: c1, width: c2 - c1 + 1, height: r2 - r1 + 1 };
        self.model.paste_csv_string(&area, text)
    }

    pub fn stats(&self) -> Stats {
        let sheet = self.model.get_selected_sheet();
        let (r1, c1, r2, c2) = self.selection();
        let (ur, uc) = self.used(sheet);
        let mut s = Stats::default();
        for r in r1..=r2.min(ur) {
            for c in c1..=c2.min(uc) {
                match self.model.get_model().get_cell_value_by_index(sheet, r, c) {
                    Ok(calc::cell::CellValue::Number(n)) => {
                        s.count += 1;
                        s.numbers += 1;
                        s.sum += n;
                    }
                    Ok(calc::cell::CellValue::None) | Err(_) => {}
                    Ok(_) => s.count += 1,
                }
            }
        }
        s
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

    /// The next cell after the active one (row by row, wrapping) whose
    /// shown value contains `needle`.
    pub fn find(&self, needle: &str) -> Option<(i32, i32)> {
        if needle.is_empty() {
            return None;
        }
        let sheet = self.model.get_selected_sheet();
        let (rows, cols) = self.used(sheet);
        let (_, r0, c0) = self.model.get_selected_cell();
        let n = (rows * cols) as i64;
        let start = ((r0 - 1) as i64 * cols as i64 + (c0 - 1) as i64).clamp(0, n.max(1) - 1);
        (1..=n).map(|k| (start + k) % n).map(|i| ((i / cols as i64) as i32 + 1, (i % cols as i64) as i32 + 1)).find(|&(r, c)| {
            self.model.get_formatted_cell_value(sheet, r, c).is_ok_and(|v| v.contains(needle)) || self.model.get_cell_content(sheet, r, c).is_ok_and(|v| v.contains(needle))
        })
    }

    /// Replace `needle` with `with` in every constant cell of the sheet
    /// (formulas are left alone); returns how many cells changed.
    pub fn replace_all(&mut self, needle: &str, with: &str) -> usize {
        if needle.is_empty() {
            return 0;
        }
        let sheet = self.model.get_selected_sheet();
        let (rows, cols) = self.used(sheet);
        let mut n = 0;
        for r in 1..=rows {
            for c in 1..=cols {
                let v = self.model.get_cell_content(sheet, r, c).unwrap_or_default();
                if !v.starts_with('=') && v.contains(needle) && self.model.set_user_input(sheet, r, c, &v.replace(needle, with)).is_ok() {
                    n += 1;
                }
            }
        }
        if n > 0 {
            self.model.evaluate();
        }
        n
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
                self.model.set_rows_hidden(sheet, r, r, true)?;
                hidden += 1;
            }
        }
        Ok(hidden)
    }

    /// 清除筛选: show every row of the used range again.
    pub fn clear_filter(&mut self) -> Result<(), String> {
        let sheet = self.model.get_selected_sheet();
        let (rows, _) = self.used(sheet);
        let hidden: Vec<i32> = (1..=rows).filter(|&r| self.model.get_model().is_row_hidden(sheet, r).unwrap_or(false)).collect();
        for r in hidden {
            self.model.set_rows_hidden(sheet, r, r, false)?;
        }
        Ok(())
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

#[cfg(test)]
mod tests {
    use super::*;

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
}
