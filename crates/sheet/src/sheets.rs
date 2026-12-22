//! 工作表标签: move, copy, hide / unhide and tab color. IronCalc models the
//! order, state and color; the metadata this crate keys by sheet name
//! (filters, print settings, validations, notes) follows a copied sheet.
//! IronCalc writes `state` but no `tabColor`, so [`apply`] puts it in
//! `sheetPr` after the merge.

use crate::calc::types::{Color, SheetState};
use crate::Workbook;
use pureoffice_opc::Package;

impl Workbook {
    pub fn sheet_visible(&self, sheet: u32) -> bool {
        self.model.get_model().workbook.worksheet(sheet).is_ok_and(|w| w.state == SheetState::Visible)
    }

    /// Indexes of the sheets the tab strip shows.
    pub fn visible_sheets(&self) -> Vec<u32> {
        (0..self.sheet_names().len() as u32).filter(|&s| self.sheet_visible(s)).collect()
    }

    /// (index, name) of hidden sheets (very hidden ones included).
    pub fn hidden_sheets(&self) -> Vec<(u32, String)> {
        self.sheet_names().into_iter().enumerate().filter(|(i, _)| !self.sheet_visible(*i as u32)).map(|(i, n)| (i as u32, n)).collect()
    }

    /// Hide a sheet; the last visible one cannot be hidden. The selection
    /// moves to the next visible sheet.
    pub fn hide_sheet(&mut self, sheet: u32) -> Result<(), String> {
        if !self.sheet_visible(sheet) { return Ok(()) }
        if self.visible_sheets().len() < 2 { return Err("A workbook must keep at least one visible sheet".into()) }
        self.model.hide_sheet(sheet)
    }

    pub fn unhide_sheet(&mut self, sheet: u32) -> Result<(), String> {
        self.model.unhide_sheet(sheet)?;
        self.model.set_selected_sheet(sheet)
    }

    /// Move `from` to position `to` (both 0-based, `to` in the new order).
    pub fn move_sheet(&mut self, from: u32, to: u32) -> Result<(), String> {
        self.model.move_sheet(from, to)
    }

    /// Copy `sheet` to position `to` (`None`: after the source); returns
    /// the copy's index. Charts and pivots stay with the original.
    pub fn copy_sheet(&mut self, sheet: u32, to: Option<u32>) -> Result<u32, String> {
        let Some(source) = self.sheet_name(sheet) else { return Err(format!("Invalid worksheet index {sheet}")) };
        self.model.duplicate_sheet(sheet)?;
        let mut index = self.model.get_selected_sheet();
        let Some(copy) = self.sheet_name(index) else { return Err("Copied sheet is missing".into()) };
        if let Some(filter) = self.filters.get(&source).cloned() { self.filters.insert(copy.clone(), filter); }
        if let Some(print) = self.print.get(&source).cloned() { self.print.insert(copy.clone(), print); self.print_dirty.insert(copy.clone()); }
        if let Some(mut rules) = self.validations.get(&source).cloned() {
            // As in the copied cells' formulas, the sheet's own name now means the copy.
            for rule in &mut rules { rule.rename_sheet(&source, &copy); }
            self.validations.insert(copy.clone(), rules);
        }
        self.validation_dirty.insert(copy.clone());
        if !self.comments_locked.contains(&source) && let Some(notes) = self.comments.get(&source).cloned() { self.comments.insert(copy.clone(), notes); }
        self.x.copied(&source, &copy);
        self.sync_calc_tables(&[]);
        self.comments_dirty.insert(copy);
        if let Some(to) = to && to != index {
            let to = to.min(self.sheet_names().len() as u32 - 1);
            self.model.move_sheet(index, to)?;
            index = to;
        }
        self.model.set_selected_sheet(index)?;
        Ok(index)
    }

    pub fn tab_color(&self, sheet: u32) -> Option<u32> {
        let ws = self.model.get_model().workbook.worksheet(sheet).ok()?;
        if ws.color == Color::None { return None }
        let hex = self.model.resolve_color(&ws.color);
        let h = hex.trim_start_matches('#');
        let h = if h.len() == 8 { &h[2..] } else { h };
        u32::from_str_radix(h, 16).ok().filter(|_| h.len() == 6)
    }

    pub fn set_tab_color(&mut self, sheet: u32, rgb: Option<u32>) -> Result<(), String> {
        let color = rgb.map_or(Color::None, |c| Color::Rgb(format!("#{c:06X}")));
        self.model.set_sheet_color(sheet, &color)
    }
}

/// `<tabColor rgb="FFRRGGBB"/>` as the first child of `sheetPr` for every
/// colored sheet; an uncolored sheet loses any tabColor the merge kept.
pub(crate) fn apply(pkg: &mut Package, wb: &Workbook) {
    let Some(main) = pkg.main_part() else { return };
    for (name, part) in crate::preserve::sheet_parts(pkg, &main) {
        let Some(sheet) = wb.sheet_names().iter().position(|n| *n == name) else { continue };
        let Some(xml) = pkg.text(&part) else { continue };
        let tab = wb.tab_color(sheet as u32).map(|c| format!("<tabColor rgb=\"FF{c:06X}\"/>"));
        let next = set_tab_color(&xml, tab.as_deref());
        if next != xml { pkg.put(&part, next, None); }
    }
}

fn set_tab_color(xml: &str, frag: Option<&str>) -> String {
    let Some(start) = find_tag(xml, "sheetPr") else {
        return match frag {
            Some(f) => crate::preserve::set_child(xml, "sheetPr", crate::preserve::SHEET_ORDER, Some(&format!("<sheetPr>{f}</sheetPr>"))),
            None => xml.to_string(),
        };
    };
    let Some(gt) = xml[start..].find('>').map(|i| start + i) else { return xml.to_string() };
    if xml[..gt].ends_with('/') {
        let Some(f) = frag else { return xml.to_string() };
        return format!("{}>{f}</sheetPr>{}", xml[..gt - 1].trim_end(), &xml[gt + 1..]);
    }
    let Some(close) = xml[gt..].find("</sheetPr>").map(|i| gt + i) else { return xml.to_string() };
    let mut inner = xml[gt + 1..close].to_string();
    while let Some(i) = find_tag(&inner, "tabColor") {
        let end = match (inner[i..].find("/>"), inner[i..].find("</tabColor>")) {
            (Some(a), Some(b)) if b < a => i + b + "</tabColor>".len(),
            (Some(a), _) => i + a + 2,
            (None, Some(b)) => i + b + "</tabColor>".len(),
            (None, None) => break,
        };
        inner.replace_range(i..end, "");
    }
    format!("{}{}{inner}{}", &xml[..gt + 1], frag.unwrap_or(""), &xml[close..])
}

/// Byte offset of `<name` followed by a delimiter (not `<nameSuffix`).
fn find_tag(xml: &str, name: &str) -> Option<usize> {
    let needle = format!("<{name}");
    let mut from = 0;
    while let Some(i) = xml[from..].find(&needle).map(|i| from + i) {
        let after = xml.as_bytes().get(i + needle.len()).copied();
        if matches!(after, Some(b' ' | b'>' | b'/' | b'\t' | b'\n' | b'\r')) { return Some(i) }
        from = i + needle.len();
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::history::WorkbookHistory;
    use pureoffice_opc::FileKind;

    fn book() -> Workbook {
        let mut w = Workbook::new("tabs");
        w.model.new_sheet().unwrap();
        w.model.new_sheet().unwrap();
        for (s, v) in [(0, "a"), (1, "b"), (2, "c")] { w.model.set_user_input(s, 1, 1, v).unwrap(); }
        w
    }

    fn sheet_xml(bytes: &[u8], name: &str) -> String {
        let pkg = Package::read(bytes).unwrap();
        let main = pkg.main_part().unwrap();
        let part = crate::preserve::sheet_parts(&pkg, &main).into_iter().find(|(n, _)| n == name).unwrap().1;
        pkg.text(&part).unwrap()
    }

    #[test]
    fn tab_color_hidden_state_and_order_round_trip_through_xlsx_and_xls() {
        let mut w = book();
        w.set_tab_color(1, Some(0xC00000)).unwrap();
        w.hide_sheet(2).unwrap();
        w.move_sheet(0, 1).unwrap();
        assert_eq!(w.sheet_names(), vec!["Sheet2", "Sheet1", "Sheet3"]);
        assert_eq!(w.tab_color(0), Some(0xC00000));
        let bytes = w.save(FileKind::Xlsx).unwrap();
        assert!(sheet_xml(&bytes, "Sheet2").contains("<sheetPr><tabColor rgb=\"FFC00000\"/></sheetPr>"));
        let back = Workbook::open(&bytes, FileKind::Xlsx, "tabs").unwrap();
        assert_eq!(back.sheet_names(), vec!["Sheet2", "Sheet1", "Sheet3"]);
        assert_eq!(back.tab_color(0), Some(0xC00000));
        assert_eq!(back.tab_color(1), None);
        assert_eq!(back.hidden_sheets(), vec![(2, "Sheet3".to_string())]);
        assert_eq!(back.model.get_formatted_cell_value(0, 1, 1).unwrap(), "b");
        // Recolor and clear on the reopened file: the kept sheetPr follows.
        let mut back = back;
        back.set_tab_color(0, None).unwrap();
        back.set_tab_color(1, Some(0x00B050)).unwrap();
        let again = back.save(FileKind::Xlsx).unwrap();
        assert!(!sheet_xml(&again, "Sheet2").contains("tabColor"));
        assert!(sheet_xml(&again, "Sheet1").contains("<tabColor rgb=\"FF00B050\"/>"));
        let xls = Workbook::open(&w.save(FileKind::Xls).unwrap(), FileKind::Xls, "tabs.xls").unwrap();
        assert_eq!(xls.hidden_sheets(), vec![(2, "Sheet3".to_string())]);
    }

    #[test]
    fn last_visible_sheet_cannot_hide_and_unhide_selects_it() {
        let mut w = book();
        w.hide_sheet(0).unwrap();
        w.hide_sheet(1).unwrap();
        assert!(w.hide_sheet(2).is_err());
        assert_eq!(w.visible_sheets(), vec![2]);
        w.unhide_sheet(0).unwrap();
        assert_eq!(w.model.get_selected_sheet(), 0);
        assert_eq!(w.visible_sheets(), vec![0, 2]);
    }

    #[test]
    fn copied_sheet_takes_its_metadata_and_undoes_in_one_step() {
        let mut w = book();
        w.set_comment(0, 1, 1, "Ann", "note").unwrap();
        let mut ps = w.page_setup(0);
        ps.landscape = true;
        w.set_page_setup(0, ps);
        let mut history = WorkbookHistory::new(&w);
        let index = w.copy_sheet(0, Some(3)).unwrap();
        assert!(history.record(&w));
        assert_eq!(index, 3);
        let name = w.sheet_name(3).unwrap();
        assert_eq!(w.model.get_formatted_cell_value(3, 1, 1).unwrap(), "a");
        assert_eq!(w.comment_at(3, 1, 1).unwrap().text, "note");
        assert!(w.page_setup(3).landscape);
        let bytes = w.save(FileKind::Xlsx).unwrap();
        let back = Workbook::open(&bytes, FileKind::Xlsx, "copy").unwrap();
        assert_eq!(back.sheet_name(3).unwrap(), name);
        assert_eq!(back.comment_at(3, 1, 1).unwrap().text, "note");
        assert!(history.undo(&mut w).unwrap());
        assert_eq!(w.sheet_names().len(), 3);
        assert!(w.comment_at(0, 1, 1).is_some());
        assert!(history.redo(&mut w).unwrap());
        assert_eq!(w.sheet_names().len(), 4);
    }

    /// 数据验证 and 条件格式 of a copy that name their own sheet read the copy,
    /// also after saving; what they say of other sheets stays.
    #[test]
    fn a_copys_rules_read_the_copy() {
        use crate::calc::cf_types::CfRuleInput;
        use crate::data_validation::{DataValidation, DvKind, DvOperator};
        let mut w = Workbook::new("rules");
        w.model.new_sheet().unwrap();
        w.rename_sheet(0, "甲's").unwrap();
        for (r, v) in ["一", "二", "三"].iter().enumerate() { w.model.set_user_input(0, r as i32 + 1, 1, v).unwrap(); w.model.set_user_input(1, r as i32 + 1, 1, &format!("外{v}")).unwrap(); }
        w.model.set_user_input(0, 1, 4, "5").unwrap();
        w.model.set_user_input(0, 1, 3, "3").unwrap();
        let rule = |sqref: &str, kind, f1: &str, f2: Option<&str>| DataValidation { sqref: sqref.into(), kind, operator: DvOperator::Between, formula1: Some(f1.into()), formula2: f2.map(Into::into), show_error: true, ..Default::default() };
        w.dv_add(0, rule("B1", DvKind::List, "'甲''s'!$A$1:$A$3", None)).unwrap();
        w.dv_add(0, rule("B2", DvKind::List, "Sheet2!$A$1:$A$3", None)).unwrap();
        w.dv_add(0, rule("B3", DvKind::Whole, "Sheet2!$D$1", Some("'甲''s'!$D$1"))).unwrap();
        w.model.add_conditional_formatting(0, "C1", CfRuleInput::Formula { formula: "'甲''s'!$D$1>4".into(), format: crate::fill_style(Some("#FF0000"), None), stop_if_true: false }).unwrap();
        let before = w.dv_list(0);
        let copy = w.copy_sheet(0, None).unwrap();
        let name = w.sheet_name(copy).unwrap();
        let quoted = format!("'{}'", name.replace('\'', "''"));
        assert_eq!(w.dv_list(0), before, "the source keeps its own");
        let formulas = |w: &Workbook| w.dv_list(copy).into_iter().map(|r| (r.formula1.unwrap(), r.formula2)).collect::<Vec<_>>();
        let want = vec![(format!("{quoted}!$A$1:$A$3"), None), ("Sheet2!$A$1:$A$3".to_string(), None), ("Sheet2!$D$1".to_string(), Some(format!("{quoted}!$D$1")))];
        assert_eq!(formulas(&w), want);
        let red = |w: &Workbook, sheet| w.model.get_extended_cell_style(sheet, 1, 3).unwrap().style.fill.color != Color::None;
        assert!(red(&w, 0) && red(&w, copy));
        // A change on the copy counts there, and only there.
        w.model.set_user_input(copy, 2, 1, "新").unwrap();
        w.model.set_user_input(copy, 1, 4, "1").unwrap();
        let back = Workbook::open(&w.save(FileKind::Xlsx).unwrap(), FileKind::Xlsx, "rules").unwrap();
        for w in [&w, &back] {
            assert_eq!(formulas(w), want);
            assert_eq!((w.dv_list_values(copy, 1, 2), w.dv_list_values(0, 1, 2)), (vec!["一".into(), "新".into(), "三".into()], vec!["一".into(), "二".into(), "三".into()]));
            assert_eq!(w.dv_list_values(copy, 2, 2), ["外一", "外二", "外三"]);
            assert_eq!((red(w, 0), red(w, copy)), (true, false));
        }
        // Renaming takes the conditional format along too.
        w.rename_sheet(0, "乙").unwrap();
        assert!(red(&w, 0) && !red(&w, copy));
        w.model.set_user_input(0, 1, 4, "0").unwrap();
        assert!(!red(&w, 0));
    }

    #[test]
    fn tab_color_edits_only_its_own_child_of_sheet_pr() {
        let xml = "<worksheet><sheetPr codeName=\"S\"><tabColor theme=\"5\"/><pageSetUpPr fitToPage=\"1\"/></sheetPr><sheetData/></worksheet>";
        assert_eq!(set_tab_color(xml, Some("<tabColor rgb=\"FF112233\"/>")), "<worksheet><sheetPr codeName=\"S\"><tabColor rgb=\"FF112233\"/><pageSetUpPr fitToPage=\"1\"/></sheetPr><sheetData/></worksheet>");
        assert_eq!(set_tab_color(xml, None), "<worksheet><sheetPr codeName=\"S\"><pageSetUpPr fitToPage=\"1\"/></sheetPr><sheetData/></worksheet>");
        assert_eq!(set_tab_color("<worksheet><sheetPr codeName=\"S\"/><sheetData/></worksheet>", Some("<tabColor rgb=\"FF000000\"/>")), "<worksheet><sheetPr codeName=\"S\"><tabColor rgb=\"FF000000\"/></sheetPr><sheetData/></worksheet>");
        assert_eq!(set_tab_color("<worksheet><sheetData/></worksheet>", Some("<tabColor rgb=\"FF000000\"/>")), "<worksheet><sheetPr><tabColor rgb=\"FF000000\"/></sheetPr><sheetData/></worksheet>");
    }
}
