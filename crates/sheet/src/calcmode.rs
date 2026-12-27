//! 计算选项: 自动 / 除模拟运算表外自动 / 手动 (`<calcPr calcMode>`), with
//! 开始计算 (F9) and 计算工作表 (Shift+F9). Manual mode pauses IronCalc's
//! evaluation; edits then keep the old results until a recalculation, a file
//! too, and only a formula just entered is calculated, from those results.

use crate::{Workbook, calc};
use calc::types::{Cell, FormulaValue};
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

/// Whether the workbook opens with the results it was saved with: calculation
/// is manual and the file asks for no full calculation. Formulas saved without
/// a result (other programs leave them out) are marked to be calculated.
pub(crate) fn keep_saved(pkg: &pureoffice_opc::Package, wb: &mut calc::types::Workbook) -> bool {
    let Some(main) = pkg.main_part() else { return false };
    let Some(root) = pkg.text(&main).and_then(|t| parse(&t)) else { return false };
    let Some(pr) = root.child("calcPr") else { return false };
    if pr.attr("calcMode") != Some("manual") || matches!(pr.attr("fullCalcOnLoad"), Some("1" | "true")) { return false }
    for (name, part) in crate::preserve::sheet_parts(pkg, &main) {
        let Some(ws) = wb.worksheets.iter_mut().find(|w| w.name == name) else { continue };
        let Some(root) = pkg.text(&part).and_then(|t| parse(&t)) else { continue };
        let mut row = 0;
        for line in root.child("sheetData").iter().flat_map(|d| &d.children) {
            row = line.attr("r").and_then(|r| r.parse().ok()).unwrap_or(row + 1);
            let mut col = 0;
            for cell in &line.children {
                (row, col) = cell.attr("r").and_then(crate::autofilter::cell_ref).unwrap_or((row, col + 1));
                if cell.child("f").is_none() || cell.child("v").is_some() { continue }
                if let Some(Cell::CellFormula { v, .. } | Cell::ArrayFormula { v, .. }) = ws.sheet_data.cell_mut(row, col) { *v = FormulaValue::Unevaluated; }
            }
        }
    }
    true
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
    /// Manual calculation still gives a formula just entered its result.
    pub fn sync_calc(&mut self) {
        if self.calc_mode() != CalcMode::Manual { return self.model.resume_evaluation() }
        self.model.pause_evaluation();
        self.model.evaluate_pending();
    }

    /// After an edit: evaluates what it has an effect on, unless calculation
    /// is manual.
    pub fn auto_evaluate(&mut self) {
        self.sync_calc();
        if self.calc_mode() != CalcMode::Manual { self.model.evaluate(); }
    }

    /// Runs an edit and evaluates once after it. IronCalc evaluates in each of
    /// its own edits, so an edit with [`Workbook::auto_evaluate`] after it did
    /// everything twice, and one made of `n` inputs `n + 1` times.
    pub fn evaluate_once<T>(&mut self, edit: impl FnOnce(&mut Workbook) -> T) -> T {
        self.model.pause_evaluation();
        let out = edit(self);
        self.auto_evaluate();
        out
    }

    /// Whether 模拟运算表 follow every edit.
    pub fn data_tables_auto(&self) -> bool { self.calc_mode() == CalcMode::Auto }

    /// 开始计算 (F9): every formula and 模拟运算表.
    pub fn recalc(&mut self) -> Result<(), String> {
        self.model.evaluate_all();
        if self.has_data_tables() { self.refresh_data_tables()?; }
        Ok(())
    }

    /// 计算工作表 (Shift+F9): only this sheet shows new results.
    pub fn recalc_sheet(&mut self, sheet: u32) -> Result<(), String> {
        self.model.evaluate_sheet(sheet);
        self.fill_data_tables(Some(sheet), None)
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

    /// An edit is evaluated once, after it, however many inputs it is made of.
    #[test]
    fn evaluate_once_waits_for_the_end_of_the_edit() {
        let mut wb = Workbook::new("calc");
        for (r, c, v) in [(1, 1, "1"), (2, 1, "1"), (1, 2, "=A1+A2")] { wb.model.set_user_input(0, r, c, v).unwrap(); }
        let during = wb.evaluate_once(|w| {
            w.model.set_user_input(0, 1, 1, "5").unwrap();
            let one = shown(w, 0, 1, 2);
            w.model.set_user_input(0, 2, 1, "6").unwrap();
            [one, shown(w, 0, 1, 2)]
        });
        assert_eq!((during, shown(&wb, 0, 1, 2)), (["2".into(), "2".into()], "11".into()));
        // The model evaluates by itself again, also after an edit that failed half way.
        wb.model.set_user_input(0, 1, 1, "7").unwrap();
        assert_eq!(shown(&wb, 0, 1, 2), "13");
        assert!(wb.evaluate_once(|w| { w.model.set_user_input(0, 1, 3, "=B1*2")?; w.model.set_user_input(0, 0, 0, "x") }).is_err());
        assert_eq!(shown(&wb, 0, 1, 3), "26");
        wb.model.set_user_input(0, 1, 1, "8").unwrap();
        assert_eq!(shown(&wb, 0, 1, 3), "28");
        assert_eq!((wb.replace_all("6", "1"), shown(&wb, 0, 1, 2)), (1, "9".into()));
        // Manual calculation: only what was just entered gets a result.
        wb.set_calc_mode(CalcMode::Manual);
        wb.evaluate_once(|w| { w.model.set_user_input(0, 1, 1, "100").unwrap(); w.model.set_user_input(0, 1, 4, "=B1+1").unwrap(); });
        assert_eq!([(1, 2), (1, 3), (1, 4)].map(|(r, c)| shown(&wb, 0, r, c)), ["9", "18", "10"]);
        wb.recalc().unwrap();
        assert_eq!([(1, 2), (1, 3), (1, 4)].map(|(r, c)| shown(&wb, 0, r, c)), ["101", "202", "102"]);
    }

    /// Saved before F9, a manual workbook opens with the results it showed.
    #[test]
    fn results_waiting_for_f9_round_trip() {
        let mut wb = Workbook::new("calc");
        for (r, c, v) in [(1, 1, "1"), (1, 2, "=A1*10"), (1, 3, "=B1&\"\"")] { wb.model.set_user_input(0, r, c, v).unwrap(); }
        wb.select((1, 2), (1, 2));
        wb.cf_add(calc::cf_types::CfRuleInput::CellIs { operator: calc::cf_types::ValueOperator::GreaterThan, formula: "40".into(), formula2: None, format: crate::fill_style(Some("#FFC7CE"), None), stop_if_true: false }).unwrap();
        wb.set_calc_mode(CalcMode::Manual);
        wb.model.set_user_input(0, 1, 1, "5").unwrap();
        // A formula entered meanwhile is calculated from what is shown.
        wb.model.set_user_input(0, 2, 1, "=B1+1").unwrap();
        assert!(Workbook::open(&wb.save(FileKind::Xlsx).unwrap(), FileKind::Xlsx, "calc").is_ok_and(|b| shown(&b, 0, 2, 1) == "11"), "saved straight after typing");
        wb.auto_evaluate();
        let all = |wb: &Workbook| [(1, 1), (1, 2), (1, 3), (2, 1)].map(|(r, c)| shown(wb, 0, r, c));
        let tinted = |wb: &Workbook| wb.model.get_extended_cell_style(0, 1, 2).unwrap().style.fill.color != calc::types::Color::None;
        assert_eq!(all(&wb), ["5", "10", "10", "11"]);
        let bytes = wb.save(FileKind::Xlsx).unwrap();
        let mut back = Workbook::open(&bytes, FileKind::Xlsx, "calc").unwrap();
        assert_eq!((all(&back), back.calc_mode(), tinted(&back)), (all(&wb), CalcMode::Manual, false));
        // Undo, other changes and another save leave them alone too.
        let mut h = crate::history::WorkbookHistory::new(&back);
        back.model.set_user_input(0, 1, 1, "6").unwrap();
        back.auto_evaluate();
        h.record(&back);
        assert!(h.undo(&mut back).unwrap());
        assert_eq!((all(&back), tinted(&back)), (all(&wb), false));
        assert_eq!(back.save(FileKind::Xlsx).map(|b| all(&Workbook::open(&b, FileKind::Xlsx, "calc").unwrap())).unwrap(), all(&wb));
        back.cf_delete(0, 0).unwrap();
        assert_eq!(all(&back), all(&wb), "removing a rule is no F9");
        back.recalc().unwrap();
        assert_eq!(all(&back), ["5", "50", "50", "51"]);
        // A file that asks for a full calculation gets it.
        let mut pkg = Package::read(&bytes).unwrap();
        let book = pkg.text("xl/workbook.xml").unwrap();
        pkg.put("xl/workbook.xml", book.replace("<calcPr calcMode=\"manual\"/>", "<calcPr calcMode=\"manual\" fullCalcOnLoad=\"1\"/>"), None);
        let full = Workbook::open(&pkg.write(), FileKind::Xlsx, "calc").unwrap();
        assert_eq!((all(&full), full.calc_mode()), (["5", "50", "50", "51"].map(String::from), CalcMode::Manual));
        // Another program's formula without a result is calculated, the rest is not.
        let mut pkg = Package::read(&bytes).unwrap();
        let part = "xl/worksheets/sheet1.xml";
        let xml = pkg.text(part).unwrap();
        let (a, b) = xml.split_once("<c r=\"A2\"").unwrap();
        let (cell, rest) = b.split_once("</c>").unwrap();
        assert!(cell.contains("<v>11</v>"), "{cell}");
        pkg.put(part, format!("{a}<c r=\"A2\"{}</c>{rest}", cell.replace("<v>11</v>", "")), None);
        assert_eq!(all(&Workbook::open(&pkg.write(), FileKind::Xlsx, "calc").unwrap()), all(&wb));
    }

    #[test]
    fn creating_a_pivot_keeps_manual_results() {
        let mut wb = Workbook::new("calc");
        wb.fill(0, &[vec!["Region".into(), "Sales".into()], vec!["East".into(), "10".into()]]).unwrap();
        for (c, v) in [(5, "1"), (6, "=E1*10")] { wb.model.set_user_input(0, 1, c, v).unwrap(); }
        wb.set_calc_mode(CalcMode::Manual);
        wb.model.set_user_input(0, 1, 5, "5").unwrap();
        let spec = crate::pivot::PivotSpec { source: wb.sheet_name(0).unwrap(), range: (1, 1, 2, 2), rows:vec![0],columns:vec![],values:vec![crate::pivot::PivotValue { field:1,aggregate:crate::pivot::Aggregate::Sum }],filters:vec![],date_group:None,numeric_group:None, manual_groups:vec![],target: String::new() };
        wb.create_pivot(spec).unwrap();
        assert_eq!(shown(&wb, 0, 1, 6), "10");
        wb.model.set_user_input(0, 1, 5, "7").unwrap();
        assert_eq!(shown(&wb, 0, 1, 6), "10", "calculation is still manual");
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
