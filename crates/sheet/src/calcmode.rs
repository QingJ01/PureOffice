//! 计算选项: 自动 / 除模拟运算表外自动 / 手动 (`<calcPr calcMode>`), with
//! 开始计算 (F9) and 计算工作表 (Shift+F9). Manual mode pauses IronCalc's
//! evaluation; edits then keep the old results until a recalculation.

use crate::Workbook;
use pureoffice_opc::xml::{esc, parse};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CalcMode { #[default] Auto, AutoNoTable, Manual }

/// The workbook's `calcPr`: the mode plus the other attributes, kept as read.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct CalcPr { pub mode: CalcMode, pub extra: Vec<(String, String)> }

pub(crate) fn read(pkg: &pureoffice_opc::Package, x: &mut crate::ext::Ext) {
    let Some(main) = pkg.main_part() else { return };
    let Some(root) = pkg.text(&main).and_then(|t| parse(&t)) else { return };
    let Some(pr) = root.child("calcPr") else { return };
    let mode = match pr.attr("calcMode") { Some("manual") => CalcMode::Manual, Some("autoNoTable") => CalcMode::AutoNoTable, _ => CalcMode::Auto };
    // Cached results are ours after a save, so no forced full calculation is kept.
    let extra = pr.attrs.iter().filter(|(k, _)| !matches!(k.as_str(), "calcMode" | "fullCalcOnLoad")).cloned().collect();
    x.book.calc = CalcPr { mode, extra };
}

pub(crate) fn apply(pkg: &mut pureoffice_opc::Package, wb: &Workbook) {
    let pr = &wb.x.book.calc;
    if *pr == CalcPr::default() { return }
    let Some(main) = pkg.main_part() else { return };
    let Some(xml) = pkg.text(&main) else { return };
    let mut el = String::from("<calcPr");
    match pr.mode { CalcMode::Manual => el += " calcMode=\"manual\"", CalcMode::AutoNoTable => el += " calcMode=\"autoNoTable\"", CalcMode::Auto => {} }
    for (k, v) in &pr.extra { el += &format!(" {k}=\"{}\"", esc(v)); }
    el += "/>";
    pkg.put(&main, crate::preserve::set_child(&xml, "calcPr", crate::preserve::BOOK_ORDER, Some(&el)), None);
}

impl Workbook {
    pub fn calc_mode(&self) -> CalcMode { self.x.book.calc.mode }

    /// 计算选项; leaving manual mode recalculates at once.
    pub fn set_calc_mode(&mut self, mode: CalcMode) {
        self.x.book.calc.mode = mode;
        self.sync_calc();
        if mode != CalcMode::Manual { self.model.evaluate(); }
        if mode == CalcMode::Auto && self.has_data_tables() { let _ = self.refresh_data_tables(); }
    }

    /// IronCalc's own evaluation follows the mode (after opening or undo).
    pub fn sync_calc(&mut self) {
        if self.calc_mode() == CalcMode::Manual { self.model.pause_evaluation() } else { self.model.resume_evaluation() }
    }

    /// After an edit: evaluates unless calculation is manual.
    pub fn auto_evaluate(&mut self) {
        self.sync_calc();
        if self.calc_mode() != CalcMode::Manual { self.model.evaluate(); }
    }

    /// Whether 模拟运算表 follow every edit.
    pub fn data_tables_auto(&self) -> bool { self.calc_mode() == CalcMode::Auto }

    /// 开始计算 (F9): every formula and 模拟运算表.
    pub fn recalc(&mut self) -> Result<(), String> {
        self.model.evaluate();
        if self.has_data_tables() { self.refresh_data_tables()?; }
        Ok(())
    }

    /// 计算工作表 (Shift+F9): only this sheet shows new results.
    pub fn recalc_sheet(&mut self, sheet: u32) -> Result<(), String> {
        self.model.evaluate_sheet(sheet);
        let name = self.sheet_name(sheet).unwrap_or_default();
        let mut done = Ok(());
        for dt in self.x.sheets.get(&name).map(|s| s.data_tables.clone()).unwrap_or_default() { done = done.and(self.fill_data_table(sheet, &dt, true)); }
        done
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pureoffice_opc::{FileKind, Package};

    fn shown(wb: &Workbook, sheet: u32, r: i32, c: i32) -> String { wb.model.get_formatted_cell_value(sheet, r, c).unwrap() }

    #[test]
    fn manual_calculation_waits_for_f9_and_round_trips() {
        let mut wb = Workbook::new("calc");
        wb.model.new_sheet().unwrap();
        for (s, r, c, v) in [(0, 1, 1, "1"), (0, 1, 2, "=A1*10"), (1, 1, 1, "=Sheet1!A1+1")] { wb.model.set_user_input(s, r, c, v).unwrap(); }
        wb.model.evaluate();
        wb.set_calc_mode(CalcMode::Manual);
        wb.model.set_user_input(0, 1, 1, "5").unwrap();
        wb.auto_evaluate();
        assert_eq!((shown(&wb, 0, 1, 2), shown(&wb, 1, 1, 1)), ("10".into(), "2".into()), "manual mode keeps the old results");
        wb.recalc_sheet(1).unwrap();
        assert_eq!((shown(&wb, 0, 1, 2), shown(&wb, 1, 1, 1)), ("10".into(), "6".into()));
        wb.recalc().unwrap();
        assert_eq!(shown(&wb, 0, 1, 2), "50");
        // calcPr round trip, other attributes kept, forced full calculation dropped.
        let bytes = wb.save(FileKind::Xlsx).unwrap();
        let mut pkg = Package::read(&bytes).unwrap();
        let book = pkg.text("xl/workbook.xml").unwrap();
        assert!(book.contains("<calcPr calcMode=\"manual\"/>"), "{book}");
        let back = Workbook::open(&bytes, FileKind::Xlsx, "calc").unwrap();
        assert_eq!(back.calc_mode(), CalcMode::Manual);
        let mut back = back;
        back.model.set_user_input(0, 1, 1, "7").unwrap();
        assert_eq!(shown(&back, 0, 1, 2), "50", "a reopened manual workbook stays manual");
        pkg.put("xl/workbook.xml", book.replace("<calcPr calcMode=\"manual\"/>", "<calcPr calcId=\"191029\" calcMode=\"autoNoTable\" fullCalcOnLoad=\"1\" iterate=\"1\"/>"), None);
        let mut other = Workbook::open(&pkg.write(), FileKind::Xlsx, "calc").unwrap();
        assert_eq!(other.x.book.calc, CalcPr { mode: CalcMode::AutoNoTable, extra: vec![("calcId".into(), "191029".into()), ("iterate".into(), "1".into())] });
        assert!(!other.data_tables_auto());
        other.model.set_user_input(0, 1, 1, "2").unwrap();
        assert_eq!(shown(&other, 0, 1, 2), "20", "除模拟运算表外自动 still recalculates cells");
        let book = Package::read(&other.save(FileKind::Xlsx).unwrap()).unwrap().text("xl/workbook.xml").unwrap();
        assert!(book.contains("<calcPr calcMode=\"autoNoTable\" calcId=\"191029\" iterate=\"1\"/>"), "{book}");
        other.set_calc_mode(CalcMode::Auto);
        let book = Package::read(&other.save(FileKind::Xlsx).unwrap()).unwrap().text("xl/workbook.xml").unwrap();
        assert!(book.contains("<calcPr calcId=\"191029\" iterate=\"1\"/>"), "{book}");
        // Undo restores a fresh model: the mode is put back on it.
        let mut h = crate::history::WorkbookHistory::new(&other);
        other.set_calc_mode(CalcMode::Manual);
        h.record(&other);
        other.set_calc_mode(CalcMode::Auto);
        h.record(&other);
        assert!(h.undo(&mut other).unwrap());
        other.model.set_user_input(0, 1, 1, "3").unwrap();
        assert_eq!(shown(&other, 0, 1, 2), "20");
        // Older formats drop the mode.
        let mut r = pureoffice_opc::compatibility::Report::default();
        crate::ext::compat(&other, FileKind::Ods, &mut r);
        assert!(r.issues.iter().any(|i| i.code == "sheet.calc-mode"));
    }

    #[test]
    fn converting_a_text_number_keeps_manual_results() {
        let mut wb = Workbook::new("calc");
        for (r, c, v) in [(1, 1, "1"), (1, 2, "=A1*10"), (2, 1, "'7")] { wb.model.set_user_input(0, r, c, v).unwrap(); }
        wb.model.evaluate();
        wb.set_calc_mode(CalcMode::Manual);
        wb.model.set_user_input(0, 1, 1, "5").unwrap();
        wb.convert_text_number(0, 2, 1).unwrap();
        assert_eq!(wb.model.get_cell_type(0, 2, 1).unwrap(), crate::calc::types::CellType::Number);
        assert_eq!(shown(&wb, 0, 1, 2), "10", "F9 has not been pressed");
    }

    #[test]
    fn table_edits_keep_manual_results() {
        let mut wb = Workbook::new("calc");
        for (r, c, v) in [(1, 1, "1"), (1, 2, "=A1*10"), (3, 1, "名称"), (4, 1, "x")] { wb.model.set_user_input(0, r, c, v).unwrap(); }
        wb.model.evaluate();
        wb.set_calc_mode(CalcMode::Manual);
        wb.model.set_user_input(0, 1, 1, "5").unwrap();
        let t = wb.create_table(0, (3, 1, 4, 1), true, "TableStyleMedium2", "Table", "Column").unwrap();
        assert_eq!(shown(&wb, 0, 1, 2), "10", "creating a table is no F9");
        wb.set_table_flag(t, crate::tables::TableFlag::RowStripes, false, "").unwrap();
        assert_eq!(shown(&wb, 0, 1, 2), "10", "nor is a 表设计 check box");
        wb.recalc().unwrap();
        assert_eq!(shown(&wb, 0, 1, 2), "50");
    }

    #[test]
    fn sheet_recalculation_with_a_data_table_leaves_other_sheets_alone() {
        let mut wb = Workbook::new("calc");
        wb.model.new_sheet().unwrap();
        // Sheet1: input A1, formula B3 and a column table A4:B5; Sheet2 reads A1.
        for (s, r, c, v) in [(0, 1, 1, "1"), (0, 3, 2, "=A1*2"), (0, 4, 1, "3"), (0, 5, 1, "4"), (1, 1, 1, "=Sheet1!A1+100")] { wb.model.set_user_input(s, r, c, v).unwrap(); }
        wb.model.evaluate();
        wb.create_data_table(0, (3, 1, 5, 2), None, Some((1, 1))).unwrap();
        wb.set_calc_mode(CalcMode::Manual);
        wb.model.set_user_input(0, 1, 1, "5").unwrap();
        wb.model.set_user_input(0, 4, 1, "6").unwrap();
        wb.recalc_sheet(0).unwrap();
        assert_eq!((shown(&wb, 0, 3, 2), shown(&wb, 0, 4, 2)), ("10".into(), "12".into()), "this sheet and its table are recalculated");
        assert_eq!(shown(&wb, 1, 1, 1), "101", "the other sheet keeps its results until it is recalculated");
        wb.recalc().unwrap();
        assert_eq!(shown(&wb, 1, 1, 1), "105");
    }
}
