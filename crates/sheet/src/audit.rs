//! 公式审核: the cells a formula reads (引用单元格), the formulas that read a
//! cell (从属单元格), 错误检查 and 显示公式 (`sheetView showFormulas`).

use crate::{Workbook, calc, printing::Rect};
use calc::expressions::{lexer::util::get_tokens, token::TokenType};

/// What a formula reads: a range on a sheet.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Source { pub sheet: u32, pub range: Rect }

/// One 错误检查 finding.
#[derive(Clone, Debug, PartialEq)]
pub struct Finding { pub sheet: u32, pub row: i32, pub col: i32, pub kind: Check, pub value: String, pub content: String }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Check { Error, NumberAsText, Unprotected }

impl Check {
    pub fn label(self) -> (&'static str, &'static str) {
        match self {
            Check::Error => ("公式错误", "Error in formula"),
            Check::NumberAsText => ("以文本形式存储的数字", "Number stored as text"),
            Check::Unprotected => ("未锁定的公式单元格", "Unlocked cell containing a formula"),
        }
    }
}

/// What an error value means, for the 错误检查 list.
pub fn explain(value: &str) -> (&'static str, &'static str) {
    match value {
        "#DIV/0!" => ("除数为零", "Divide by zero"),
        "#NAME?" => ("无法识别的名称或函数", "Unrecognized name or function"),
        "#REF!" => ("引用的单元格无效", "Invalid cell reference"),
        "#VALUE!" => ("值的类型不正确", "Wrong type of value"),
        "#N/A" => ("找不到值", "Value not available"),
        "#NUM!" => ("数字无效", "Invalid number"),
        "#NULL!" => ("区域没有交集", "Ranges do not intersect"),
        "#SPILL!" | "#CIRC!" => ("循环引用或溢出", "Circular reference or spill"),
        _ => ("公式错误", "Error in formula"),
    }
}

impl Workbook {
    /// Whether a cell holds a formula: text can begin with `=` too.
    pub fn has_formula(&self, sheet: u32, r: i32, c: i32) -> bool {
        self.model.get_model().workbook.worksheet(sheet).ok().and_then(|w| w.cell(r, c)).is_some_and(|c| c.has_formula())
    }

    /// A cell's content, with the cells `Table1[列]` stands for in its place.
    pub(crate) fn content_in_ranges(&self, sheet: u32, r: i32, c: i32) -> String {
        self.model.get_model().get_cell_formula_ranges(sheet, r, c).ok().flatten().unwrap_or_else(|| self.model.get_cell_content(sheet, r, c).unwrap_or_default())
    }

    /// The ranges a cell's formula reads (named ranges resolved), in formula order, without repeats.
    pub fn precedents(&self, sheet: u32, r: i32, c: i32) -> Vec<Source> { self.reads(sheet, r, c).0 }

    /// The same, and whether it may read other cells too, which ones being
    /// known only once it is evaluated (INDIRECT, OFFSET).
    pub(crate) fn reads(&self, sheet: u32, r: i32, c: i32) -> (Vec<Source>, bool) {
        let content = self.content_in_ranges(sheet, r, c);
        let mut out = vec![];
        let open = content.strip_prefix('=').is_some_and(|formula| self.sources(sheet, formula, &mut out, 0));
        (out, open)
    }

    fn sources(&self, sheet: u32, formula: &str, out: &mut Vec<Source>, depth: u8) -> bool {
        let names = self.sheet_names();
        let mut open = false;
        let at = |s: &Option<String>| match s { None => Some(sheet), Some(n) => names.iter().position(|x| x.eq_ignore_ascii_case(n)).map(|i| i as u32) };
        let mut push = |s: Source| if !out.contains(&s) { out.push(s) };
        for t in get_tokens(formula) {
            match t.token {
                TokenType::Reference { sheet: s, row, column, .. } => if let Some(s) = at(&s) { push(Source { sheet: s, range: (row, column, row, column) }) },
                TokenType::Range { sheet: s, left, right } => if let Some(s) = at(&s) { push(Source { sheet: s, range: (left.row.min(right.row), left.column.min(right.column), left.row.max(right.row).min(1_048_576), left.column.max(right.column).min(16_384)) }) },
                TokenType::Ident(name) if ["INDIRECT", "OFFSET"].iter().any(|f| name.eq_ignore_ascii_case(f)) => open = true,
                TokenType::Ident(name) if depth < 4 => {
                    // A defined name: its own references (sheet scope first).
                    let defs = self.defined_names();
                    let def = defs.iter().find(|d| d.0.eq_ignore_ascii_case(&name) && d.1 == Some(sheet)).or_else(|| defs.iter().find(|d| d.0.eq_ignore_ascii_case(&name) && d.1.is_none()));
                    if let Some(d) = def { let mut inner = vec![]; open |= self.sources(sheet, d.2.trim_start_matches('='), &mut inner, depth + 1); for s in inner { push(s) } }
                }
                _ => {}
            }
        }
        open
    }

    /// The formula cells (any sheet) that read `sheet!r c`.
    pub fn dependents(&self, sheet: u32, r: i32, c: i32) -> Vec<(u32, i32, i32)> {
        let m = self.model.get_model();
        m.get_all_cells().into_iter().filter(|x| m.workbook.worksheets[x.index as usize].cell(x.row, x.column).is_some_and(|cell| cell.has_formula()))
            .filter(|x| self.precedents(x.index, x.row, x.column).iter().any(|s| s.sheet == sheet && (s.range.0..=s.range.2).contains(&r) && (s.range.1..=s.range.3).contains(&c)))
            .map(|x| (x.index, x.row, x.column)).collect()
    }

    /// 错误检查: formulas that give errors, numbers typed as text, and (on a
    /// protected sheet) formulas left unlocked; sheet by sheet, row by row.
    pub fn check_errors(&self) -> Vec<Finding> {
        let m = self.model.get_model();
        let mut out = vec![];
        for x in m.get_all_cells() {
            let (s, r, c) = (x.index, x.row, x.column);
            let Some(cell) = m.workbook.worksheets[s as usize].cell(r, c) else { continue };
            let content = self.model.get_cell_content(s, r, c).unwrap_or_default();
            let value = self.model.get_formatted_cell_value(s, r, c).unwrap_or_default();
            let kind = if cell.has_formula() {
                if self.model.get_cell_type(s, r, c).is_ok_and(|t| t == calc::types::CellType::ErrorValue) { Some(Check::Error) }
                else if self.x.sheets.get(&self.sheet_name(s).unwrap_or_default()).is_some_and(|e| e.protection.is_some()) && !self.cell_lock(s, r, c).locked { Some(Check::Unprotected) }
                else { None }
            } else if self.model.get_cell_type(s, r, c).is_ok_and(|t| t == calc::types::CellType::Text) && self.model.get_cell_style(s, r, c).is_ok_and(|st| st.num_fmt == "@" || content.starts_with('\'')) {
                let v = content.trim_start_matches('\'').trim();
                (!v.is_empty() && v.parse::<f64>().is_ok()).then_some(Check::NumberAsText)
            } else { None };
            // 隐藏 on a protected sheet: the cell and its result, not the formula.
            let content = if self.formula_hidden(s, r, c) { String::new() } else { content };
            if let Some(kind) = kind { out.push(Finding { sheet: s, row: r, col: c, kind, value, content }); }
        }
        out
    }

    /// 转换为数字 for a 以文本形式存储的数字 finding.
    pub fn convert_text_number(&mut self, sheet: u32, r: i32, c: i32) -> Result<(), String> {
        if !self.range_editable(sheet, (r, c, r, c)) { return Err(crate::protection::LOCKED.into()) }
        let v = self.model.get_cell_content(sheet, r, c)?.trim_start_matches('\'').trim().to_string();
        if v.parse::<f64>().is_err() { return Err("不是数字 / Not a number".into()) }
        let area = calc::expressions::types::Area { sheet, row: r, column: c, width: 1, height: 1 };
        if self.model.get_cell_style(sheet, r, c)?.num_fmt == "@" { self.model.update_range_style(&area, "num_fmt", "general")?; }
        self.model.set_user_input(sheet, r, c, &v)?;
        self.auto_evaluate();
        Ok(())
    }

    /// 显示公式 of a sheet (saved as `sheetView showFormulas`).
    pub fn show_formulas(&self, sheet: u32) -> bool { self.sheet_name(sheet).and_then(|n| self.x.sheets.get(&n)).is_some_and(|s| s.show_formulas) }
    pub fn set_show_formulas(&mut self, sheet: u32, on: bool) { if let Some(n) = self.sheet_name(sheet) { self.x.sheets.entry(n).or_default().show_formulas = on; } }
}

/// Reading `showFormulas` off the first sheet view.
pub(crate) fn read_sheet(xml: &str) -> bool {
    let Some(root) = pureoffice_opc::xml::parse(xml) else { return false };
    root.child("sheetViews").and_then(|v| v.child("sheetView")).and_then(|v| v.attr("showFormulas")).is_some_and(|v| v == "1" || v == "true")
}

/// Writing it back where it changed.
pub(crate) fn apply(pkg: &mut pureoffice_opc::Package, wb: &Workbook) {
    let Some(main) = pkg.main_part() else { return };
    for (name, part) in crate::preserve::sheet_parts(pkg, &main) {
        let now = wb.x.sheets.get(&name).is_some_and(|s| s.show_formulas);
        let was = wb.x_orig.sheets.get(&name).is_some_and(|s| s.show_formulas);
        let Some(xml) = pkg.text(&part) else { continue };
        if now == was && now == read_sheet(&xml) { continue }
        let Some(start) = xml.find("<sheetView ").or_else(|| xml.find("<sheetView>")).or_else(|| xml.find("<sheetView/>")) else { continue };
        let (tag, end, closed) = crate::outline::start_tag(&xml, start);
        let tag = crate::outline::set_attr(&tag, "showFormulas", now.then(|| "1".to_string()));
        pkg.put(&part, format!("{}{tag}{}{}", &xml[..start], if closed { "/>" } else { ">" }, &xml[end..]), None);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pureoffice_opc::FileKind;

    fn book() -> Workbook {
        let mut wb = Workbook::new("audit");
        wb.model.new_sheet().unwrap();
        wb.model.rename_sheet(1, "数据").unwrap();
        for (r, c, v) in [(1, 1, "1"), (2, 1, "2"), (3, 1, "=SUM(A1:A2)"), (1, 2, "=A3*2"), (2, 2, "=1/0"), (3, 2, "=数据!B2+Rate"), (4, 2, "=A1+A1")] { wb.model.set_user_input(0, r, c, v).unwrap(); }
        wb.model.set_user_input(1, 2, 2, "7").unwrap();
        wb.model.new_defined_name("Rate", None, "Sheet1!$A$2").unwrap();
        wb.model.evaluate();
        wb
    }

    #[test]
    fn precedents_dependents_and_error_checks() {
        let mut wb = book();
        assert_eq!(wb.precedents(0, 3, 1), [Source { sheet: 0, range: (1, 1, 2, 1) }]);
        assert_eq!(wb.precedents(0, 3, 2), [Source { sheet: 1, range: (2, 2, 2, 2) }, Source { sheet: 0, range: (2, 1, 2, 1) }]);
        assert_eq!(wb.precedents(0, 4, 2), [Source { sheet: 0, range: (1, 1, 1, 1) }]);
        assert!(wb.precedents(0, 1, 1).is_empty());
        assert_eq!(wb.dependents(0, 2, 1), [(0, 3, 1), (0, 3, 2)]);
        assert_eq!(wb.dependents(1, 2, 2), [(0, 3, 2)]);
        assert_eq!(wb.dependents(0, 3, 1), [(0, 1, 2)]);
        wb.model.set_user_input(0, 6, 1, "'42").unwrap();
        wb.model.evaluate();
        let found = wb.check_errors();
        assert_eq!(found.iter().map(|f| (f.sheet, f.row, f.col, f.kind)).collect::<Vec<_>>(), [(0, 2, 2, Check::Error), (0, 6, 1, Check::NumberAsText)]);
        assert_eq!(found[0].value, "#DIV/0!");
        assert_eq!(explain(&found[0].value).0, "除数为零");
        wb.convert_text_number(0, 6, 1).unwrap();
        assert_eq!(wb.model.get_cell_type(0, 6, 1).unwrap(), calc::types::CellType::Number);
        assert_eq!(wb.check_errors().len(), 1);
        // A formula hidden on a protected sheet is listed without its text.
        assert!(wb.check_errors()[0].content.starts_with('='));
        wb.set_cell_lock(0, (2, 2, 2, 2), crate::protection::CellLock { locked: true, hidden: true });
        assert!(wb.check_errors()[0].content.starts_with('='), "not protected yet");
        wb.protect_sheet(0, "", Default::default());
        let found = wb.check_errors();
        assert_eq!((found[0].row, found[0].col, found[0].value.as_str(), found[0].content.as_str()), (2, 2, "#DIV/0!", ""));
    }

    #[test]
    fn show_formulas_round_trips_in_the_sheet_view() {
        let mut wb = book();
        wb.set_show_formulas(0, true);
        let bytes = wb.save(FileKind::Xlsx).unwrap();
        let xml = pureoffice_opc::Package::read(&bytes).unwrap().text("xl/worksheets/sheet1.xml").unwrap();
        assert!(xml.contains("showFormulas=\"1\""), "{xml}");
        let mut back = Workbook::open(&bytes, FileKind::Xlsx, "audit").unwrap();
        assert!(back.show_formulas(0) && !back.show_formulas(1));
        back.set_show_formulas(0, false);
        let xml = pureoffice_opc::Package::read(&back.save(FileKind::Xlsx).unwrap()).unwrap().text("xl/worksheets/sheet1.xml").unwrap();
        assert!(!xml.contains("showFormulas"));
    }
}
