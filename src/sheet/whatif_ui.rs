//! 高级筛选, 单变量求解 and 模拟运算表 dialogs.

use super::*;
use super::ext::XDialog;
use super::protect_ui::Guard;

pub struct AdvFilterDialog { list: Entity<TextField>, criteria: Entity<TextField>, dest: Entity<TextField>, copy: bool, unique: bool, error: Option<SharedString> }
pub struct GoalSeekDialog { set: Entity<TextField>, target: Entity<TextField>, change: Entity<TextField>, error: Option<SharedString> }
pub struct DataTableDialog { row: Entity<TextField>, col: Entity<TextField>, error: Option<SharedString> }

fn abs_ref((r1, c1, r2, c2): (i32, i32, i32, i32)) -> String {
    let one = |r: i32, c: i32| format!("${}${r}", column_name(c));
    if (r1, c1) == (r2, c2) { one(r1, c1) } else { format!("{}:{}", one(r1, c1), one(r2, c2)) }
}

impl SheetView {
    fn err_text(e: impl Into<SharedString>) -> Option<SharedString> { Some(super::errors::engine(&e.into())) }

    /// 高级筛选: the list is the selection or the data around the cursor.
    pub fn open_adv_filter(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.dlg.is_some() || self.refuse(Guard::Filter, cx) { return }
        if !self.settle(cx) { return }
        let sheet = self.sheet();
        let (r1, c1, r2, c2) = self.wb.selection();
        let list = if (r1, c1) == (r2, c2) { self.wb.region(sheet, r1, c1) } else { (r1, c1, r2, c2) };
        let list = self.x_field("$A$1:$D$20", &abs_ref(list), window, cx);
        let criteria = self.x_field("$F$1:$G$2", "", window, cx);
        let dest = self.x_field("$I$1", "", window, cx);
        window.focus(&criteria.focus_handle(cx));
        self.dlg = Some(Dlg::X(XDialog::AdvFilter(AdvFilterDialog { list, criteria, dest, copy: false, unique: false, error: None })));
        cx.notify();
    }

    pub(super) fn adv_filter_dialog(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let Some(Dlg::X(XDialog::AdvFilter(d))) = &self.dlg else { return div().into_any_element() };
        let tr = crate::settings::tr;
        let set = |copy: bool| move |v: &mut SheetView, _: &ClickEvent, _: &mut Window, cx: &mut Context<SheetView>| { if let Some(Dlg::X(XDialog::AdvFilter(d))) = &mut v.dlg { d.copy = copy; } cx.notify(); };
        div().flex().flex_col().gap(px(10.))
            .child(crate::fd::segments()
                .child(crate::fd::segment("adv-in-place", tr("在原有区域显示筛选结果", "Filter the list in place"), !d.copy, Family::Sheet).debug_selector(|| "adv-in-place".into()).on_click(cx.listener(set(false))))
                .child(crate::fd::segment("adv-copy", tr("将筛选结果复制到其他位置", "Copy to another location"), d.copy, Family::Sheet).debug_selector(|| "adv-copy".into()).on_click(cx.listener(set(true)))))
            .child(crate::fd::field(tr("列表区域", "List range"), crate::fd::input(&d.list)))
            .child(crate::fd::field(tr("条件区域", "Criteria range"), crate::fd::input(&d.criteria)))
            .when(d.copy, |b| b.child(crate::fd::field(tr("复制到", "Copy to"), crate::fd::input(&d.dest))))
            .child(crate::fd::checkbox("adv-unique", tr("选择不重复的记录", "Unique records only"), d.unique, Family::Sheet).on_click(cx.listener(|v, _, _, cx| { if let Some(Dlg::X(XDialog::AdvFilter(d))) = &mut v.dlg { d.unique = !d.unique; } cx.notify(); })))
            .child(crate::fd::hint(tr("条件区域的第一行是列标题，下面每一行是一组“且”条件，各行之间为“或”；可用 >、<、>=、<=、<>、= 和通配符 * ?。", "The criteria range starts with column headers; conditions on one row must all hold, any row may match. Use >, <, >=, <=, <>, = and the wildcards * ?.")))
            .children(d.error.clone().map(crate::fd::error))
            .into_any_element()
    }

    pub(super) fn apply_adv_filter(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Dlg::X(XDialog::AdvFilter(d))) = &self.dlg else { return };
        let (list, crit, dest) = (d.list.read(cx).text.clone(), d.criteria.read(cx).text.clone(), d.dest.read(cx).text.clone());
        let (copy, unique) = (d.copy, d.unique);
        let sheet = self.sheet();
        let tr = crate::settings::tr;
        let result = (|| {
            let (ls, list) = self.wb.parse_area(&list, sheet).filter(|a| a.0 == sheet).ok_or(tr("列表区域无效。", "The list range is not valid.").to_string())?;
            let crit = self.wb.parse_area(&crit, sheet).ok_or(tr("条件区域无效。", "The criteria range is not valid.").to_string())?;
            let to = if copy { let (s, r) = self.wb.parse_area(&dest, sheet).ok_or(tr("“复制到”的位置无效。", "The copy-to location is not valid.").to_string())?; Some((s, r.0, r.1)) } else { None };
            self.wb.advanced_filter(ls, list, crit, to, unique)
        })();
        match result {
            Ok(n) => {
                self.close_dlg(window, cx);
                self.note = Some(format!("{} {n} {}", tr("找到", "Found"), tr("条记录", "records")).into());
                self.changed(cx);
            }
            Err(e) => {
                if let Some(Dlg::X(XDialog::AdvFilter(d))) = &mut self.dlg { d.error = Self::err_text(e); }
                cx.notify();
            }
        }
    }

    /// 全部显示 after an in-place 高级筛选.
    pub fn clear_adv_filter(&mut self, cx: &mut Context<Self>) {
        if !self.settle(cx) { return }
        let sheet = self.sheet();
        if self.wb.clear_advanced_filter(sheet).unwrap_or(false) { self.changed(cx) }
    }

    pub fn open_goal_seek(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.dlg.is_some() || self.refuse(Guard::Cells, cx) { return }
        if !self.settle(cx) { return }
        let (r, c) = self.cursor();
        let set = self.x_field("$B$1", &abs_ref((r, c, r, c)), window, cx);
        let target = self.x_field("0", "", window, cx);
        let change = self.x_field("$A$1", "", window, cx);
        window.focus(&target.focus_handle(cx));
        self.dlg = Some(Dlg::X(XDialog::GoalSeek(GoalSeekDialog { set, target, change, error: None })));
        cx.notify();
    }

    pub(super) fn goal_seek_dialog(&mut self, _cx: &mut Context<Self>) -> AnyElement {
        let Some(Dlg::X(XDialog::GoalSeek(d))) = &self.dlg else { return div().into_any_element() };
        let tr = crate::settings::tr;
        div().flex().flex_col().gap(px(10.))
            .child(crate::fd::field(tr("目标单元格", "Set cell"), crate::fd::input(&d.set)))
            .child(crate::fd::field(tr("目标值", "To value"), crate::fd::input(&d.target)))
            .child(crate::fd::field(tr("可变单元格", "By changing cell"), crate::fd::input(&d.change)))
            .children(d.error.clone().map(crate::fd::error))
            .into_any_element()
    }

    pub(super) fn apply_goal_seek(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Dlg::X(XDialog::GoalSeek(d))) = &self.dlg else { return };
        let (set, target, change) = (d.set.read(cx).text.clone(), d.target.read(cx).text.clone(), d.change.read(cx).text.clone());
        let sheet = self.sheet();
        let tr = crate::settings::tr;
        let result = (|| {
            let (_, s) = self.wb.parse_area(&set, sheet).filter(|a| a.0 == sheet).ok_or(tr("目标单元格无效。", "The set cell is not valid.").to_string())?;
            let (_, c) = self.wb.parse_area(&change, sheet).filter(|a| a.0 == sheet).ok_or(tr("可变单元格无效。", "The changing cell is not valid.").to_string())?;
            let t: f64 = target.trim().parse().map_err(|_| tr("目标值必须是数字。", "The target must be a number.").to_string())?;
            if self.wb.cell_lock(sheet, c.0, c.1).locked && self.wb.sheet_protection(sheet).is_some() { return Err(tr("可变单元格受保护。", "The changing cell is protected.").to_string()) }
            self.wb.goal_seek(sheet, (s.0, s.1), t, (c.0, c.1)).map(|x| (c, x))
        })();
        match result {
            Ok((c, x)) => {
                self.close_dlg(window, cx);
                self.note = Some(format!("{} {}{} = {x}", tr("单变量求解找到一个解：", "Goal Seek found a solution:"), column_name(c.1), c.0).into());
                self.changed(cx);
            }
            Err(e) => { if let Some(Dlg::X(XDialog::GoalSeek(d))) = &mut self.dlg { d.error = Self::err_text(e); } cx.notify(); }
        }
    }

    pub fn open_data_table(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.dlg.is_some() || self.refuse(Guard::Cells, cx) { return }
        if !self.settle(cx) { return }
        let (r1, c1, r2, c2) = self.wb.selection();
        if r2 <= r1 || c2 <= c1 { self.note = Some(crate::settings::tr("请先选择包含输入值和公式的区域。", "Select the input values and the formulas first.").into()); return cx.notify() }
        let row = self.x_field("$B$1", "", window, cx);
        let col = self.x_field("$A$1", "", window, cx);
        window.focus(&row.focus_handle(cx));
        self.dlg = Some(Dlg::X(XDialog::DataTable(DataTableDialog { row, col, error: None })));
        cx.notify();
    }

    pub(super) fn data_table_dialog(&mut self, _cx: &mut Context<Self>) -> AnyElement {
        let Some(Dlg::X(XDialog::DataTable(d))) = &self.dlg else { return div().into_any_element() };
        let tr = crate::settings::tr;
        div().flex().flex_col().gap(px(10.))
            .child(crate::fd::field(tr("输入引用行的单元格", "Row input cell"), crate::fd::input(&d.row)))
            .child(crate::fd::field(tr("输入引用列的单元格", "Column input cell"), crate::fd::input(&d.col)))
            .child(crate::fd::hint(tr("所选区域的首行或首列放输入值，旁边放公式；可只填一个输入单元格。", "Put the input values in the first row or column of the selection and the formulas beside them; one input cell is enough.")))
            .children(d.error.clone().map(crate::fd::error))
            .into_any_element()
    }

    pub(super) fn apply_data_table(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Dlg::X(XDialog::DataTable(d))) = &self.dlg else { return };
        let (row, col) = (d.row.read(cx).text.clone(), d.col.read(cx).text.clone());
        let sheet = self.sheet();
        let sel = self.wb.selection();
        let cell = |wb: &pureoffice_sheet::Workbook, t: &str| -> Result<Option<(i32, i32)>, String> {
            if t.trim().is_empty() { return Ok(None) }
            wb.parse_area(t, sheet).filter(|a| a.0 == sheet && (a.1.0, a.1.1) == (a.1.2, a.1.3)).map(|a| Some((a.1.0, a.1.1))).ok_or(crate::settings::tr("输入单元格必须是本工作表的单个单元格。", "An input cell must be one cell on this sheet.").to_string())
        };
        let result = cell(&self.wb, &row).and_then(|r| Ok((r, cell(&self.wb, &col)?))).and_then(|(r, c)| self.wb.create_data_table(sheet, sel, r, c));
        match result {
            Ok(()) => { self.close_dlg(window, cx); self.changed(cx); }
            Err(e) => { if let Some(Dlg::X(XDialog::DataTable(d))) = &mut self.dlg { d.error = Self::err_text(e); } cx.notify(); }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::{Dlg, SheetView};
    use super::super::ext::XDialog;
    use gpui::Modifiers;

    fn book() -> pureoffice_sheet::Workbook {
        let mut wb = pureoffice_sheet::Workbook::new("WhatIf");
        for (r, c, v) in [(1, 1, "地区"), (1, 2, "金额"), (2, 1, "东"), (2, 2, "10"), (3, 1, "西"), (3, 2, "20"), (4, 1, "东"), (4, 2, "30"), (1, 5, "金额"), (2, 5, ">15"), (6, 1, "0.1"), (6, 2, "=A6*1000")] { wb.model.set_user_input(0, r, c, v).unwrap(); }
        wb.model.evaluate();
        wb
    }

    fn set(cx: &mut gpui::VisualTestContext, view: &gpui::Entity<SheetView>, f: impl Fn(&SheetView) -> gpui::Entity<crate::input::TextField>, text: &str) {
        let text = text.to_string();
        view.update(cx, |v, cx| { let field = f(v); field.update(cx, |t, cx| t.set_text(&text, cx)); });
    }

    #[gpui::test]
    fn advanced_filter_goal_seek_and_data_table_dialogs(cx: &mut gpui::TestAppContext) {
        cx.update(crate::input::bind_keys);
        cx.update(super::super::bind_keys);
        let (view, cx) = cx.add_window_view(|window, cx| SheetView::build(book(), None, "WhatIf".into(), window, cx));
        cx.simulate_resize(gpui::size(gpui::px(1200.), gpui::px(800.)));
        cx.update(|window, app| view.update(app, |v, cx| { v.wb.select((2, 2), (2, 2)); v.open_adv_filter(window, cx); }));
        set(cx, &view, |v| match &v.dlg { Some(Dlg::X(XDialog::AdvFilter(d))) => d.criteria.clone(), _ => panic!("no dialog") }, "E1:E2");
        view.update(cx, |v, cx| { let Some(Dlg::X(XDialog::AdvFilter(d))) = &v.dlg else { panic!() }; assert_eq!(d.list.read(cx).text, "$A$1:$B$4"); });
        cx.update(|window, app| window.draw(app).clear());
        let b = cx.debug_bounds("sheet-dialog-confirm").unwrap();
        cx.simulate_click(b.center(), Modifiers::default());
        view.update(cx, |v, cx| {
            assert!(v.dlg.is_none());
            assert_eq!((2..=4).map(|r| v.wb.model.get_model().is_row_hidden(0, r).unwrap()).collect::<Vec<_>>(), [true, false, false]);
            v.clear_adv_filter(cx);
            assert!(!v.wb.model.get_model().is_row_hidden(0, 2).unwrap());
        });
        // 单变量求解: B6 = 250 by changing A6.
        cx.update(|window, app| view.update(app, |v, cx| { v.wb.select((6, 2), (6, 2)); v.open_goal_seek(window, cx); }));
        set(cx, &view, |v| match &v.dlg { Some(Dlg::X(XDialog::GoalSeek(d))) => d.target.clone(), _ => panic!() }, "250");
        set(cx, &view, |v| match &v.dlg { Some(Dlg::X(XDialog::GoalSeek(d))) => d.change.clone(), _ => panic!() }, "A6");
        cx.update(|window, app| view.update(app, |v, cx| v.apply_goal_seek(window, cx)));
        view.update(cx, |v, cx| {
            assert!(v.dlg.is_none(), "{:?}", v.note);
            assert_eq!(v.wb.model.get_formatted_cell_value(0, 6, 1).unwrap(), "0.25");
            v.undo(cx);
            assert_eq!(v.wb.model.get_formatted_cell_value(0, 6, 1).unwrap(), "0.1");
            for (r, val) in [(7, "0.2"), (8, "0.3")] { v.wb.model.set_user_input(0, r, 1, val).unwrap(); }
            v.wb.model.set_user_input(0, 6, 3, "=B6").unwrap();
            v.wb.model.set_user_input(0, 6, 2, "").unwrap();
            v.wb.model.set_user_input(0, 5, 2, "=A10*1000").unwrap();
            v.wb.model.evaluate();
        });
        // 模拟运算表 with an input cell under a merged one: the dialog says so.
        cx.update(|window, app| view.update(app, |v, cx| {
            v.wb.model.merge_cells(&pureoffice_sheet::calc::expressions::types::Area { sheet: 0, row: 10, column: 4, width: 2, height: 1 }).unwrap();
            v.wb.select((5, 1), (8, 2)); v.open_data_table(window, cx);
        }));
        set(cx, &view, |v| match &v.dlg { Some(Dlg::X(XDialog::DataTable(d))) => d.col.clone(), _ => panic!() }, "$E$10");
        cx.update(|window, app| view.update(app, |v, cx| v.apply_data_table(window, cx)));
        cx.update(|window, app| view.update(app, |v, cx| {
            let Some(Dlg::X(XDialog::DataTable(d))) = &v.dlg else { panic!("the dialog stays open") };
            assert_eq!(d.error, Some(super::super::errors::tool(pureoffice_sheet::tools::MERGED)));
            assert!(!v.wb.has_data_tables());
            v.close_dlg(window, cx);
        }));
        // 模拟运算表 on A5:B8 with column input A10.
        cx.update(|window, app| view.update(app, |v, cx| { v.wb.select((5, 1), (8, 2)); v.open_data_table(window, cx); }));
        set(cx, &view, |v| match &v.dlg { Some(Dlg::X(XDialog::DataTable(d))) => d.col.clone(), _ => panic!() }, "$A$10");
        cx.update(|window, app| view.update(app, |v, cx| v.apply_data_table(window, cx)));
        view.update(cx, |v, cx| {
            assert!(v.dlg.is_none(), "{:?}", v.dlg.is_some());
            assert_eq!((6..=8).map(|r| v.wb.model.get_formatted_cell_value(0, r, 2).unwrap()).collect::<Vec<_>>(), ["100", "200", "300"]);
            // A result cell can't be typed over; changing an input value refreshes.
            v.wb.model.set_user_input(0, 8, 1, "0.5").unwrap();
            v.changed(cx);
            assert_eq!(v.wb.model.get_formatted_cell_value(0, 8, 2).unwrap(), "500");
        });
        cx.update(|window, app| view.update(app, |v, cx| { v.wb.select((7, 2), (7, 2)); v.begin_edit(window, cx); v.field.update(cx, |f, cx| f.set_text("9", cx)); v.commit(cx); }));
        view.update(cx, |v, _| assert_eq!(v.wb.model.get_formatted_cell_value(0, 7, 2).unwrap(), "200"));
    }
}
