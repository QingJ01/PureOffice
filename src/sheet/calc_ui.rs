//! 计算选项 and 开始计算 / 计算工作表 (F9 / Shift+F9).

use super::*;
use pureoffice_sheet::calcmode::CalcMode;

impl SheetView {
    pub fn set_calc_mode(&mut self, mode: CalcMode, cx: &mut Context<Self>) {
        if self.wb.calc_mode() == mode { return }
        self.commit(cx);
        self.wb.set_calc_mode(mode);
        self.changed(cx);
    }

    /// F9: every formula and 模拟运算表.
    pub fn recalc(&mut self, cx: &mut Context<Self>) {
        self.commit(cx);
        if let Err(e) = self.wb.recalc() { self.note = Some(super::errors::data_table(&e)); }
        self.changed(cx);
    }

    /// Shift+F9: the active sheet only.
    pub fn recalc_sheet(&mut self, cx: &mut Context<Self>) {
        self.commit(cx);
        let s = self.sheet();
        if let Err(e) = self.wb.recalc_sheet(s) { self.note = Some(super::errors::data_table(&e)); }
        self.changed(cx);
    }
}

#[cfg(test)]
mod tests {
    use super::super::SheetView;
    use gpui::{Focusable as _, TestAppContext};
    use pureoffice_sheet::calcmode::CalcMode;

    /// A formula typed in manual mode shows its result, and the file saves.
    #[gpui::test]
    fn a_formula_typed_in_manual_mode_is_calculated(cx: &mut TestAppContext) {
        cx.update(crate::input::bind_keys); cx.update(super::super::bind_keys);
        let mut wb = pureoffice_sheet::Workbook::new("calc");
        wb.model.set_user_input(0, 1, 1, "4").unwrap();
        wb.set_calc_mode(CalcMode::Manual);
        let (view, cx) = cx.add_window_view(|window, cx| SheetView::build(wb, None, "calc".into(), window, cx));
        cx.simulate_resize(gpui::size(gpui::px(1000.), gpui::px(700.)));
        cx.update(|window, app| view.update(app, |v, cx| { v.wb.select((2, 1), (2, 1)); window.focus(&v.field.focus_handle(cx)); }));
        cx.update(|window, app| window.draw(app).clear());
        cx.simulate_input("=A1+1");
        cx.simulate_keystrokes("enter");
        view.update(cx, |v, _| {
            assert_eq!(v.wb.model.get_formatted_cell_value(0, 2, 1).unwrap(), "5");
            assert!(v.wb.save(pureoffice_opc::FileKind::Xlsx).is_ok());
        });
    }

    #[gpui::test]
    fn manual_mode_waits_for_f9_and_undoes(cx: &mut TestAppContext) {
        cx.update(crate::input::bind_keys); cx.update(super::super::bind_keys);
        let mut wb = pureoffice_sheet::Workbook::new("calc");
        wb.model.set_user_input(0, 1, 1, "1").unwrap();
        wb.model.set_user_input(0, 1, 2, "=A1*10").unwrap();
        wb.model.evaluate();
        let (view, cx) = cx.add_window_view(|window, cx| SheetView::build(wb, None, "calc".into(), window, cx));
        cx.simulate_resize(gpui::size(gpui::px(1000.), gpui::px(700.)));
        cx.update(|window, app| window.draw(app).clear());
        cx.update(|window, app| view.update(app, |v, cx| { v.set_calc_mode(CalcMode::Manual, cx); v.wb.select((1, 1), (1, 1)); window.focus(&v.field.focus_handle(cx)); }));
        cx.update(|window, app| window.draw(app).clear());
        cx.simulate_input("4");
        cx.simulate_keystrokes("enter");
        view.update(cx, |v, _| {
            assert_eq!(v.wb.model.get_formatted_cell_value(0, 1, 1).unwrap(), "4");
            assert_eq!(v.wb.model.get_formatted_cell_value(0, 1, 2).unwrap(), "10", "manual: B1 waits");
        });
        cx.simulate_keystrokes("f9");
        view.update(cx, |v, cx| {
            assert_eq!(v.wb.model.get_formatted_cell_value(0, 1, 2).unwrap(), "40");
            v.set_calc_mode(CalcMode::Auto, cx);
            v.undo(cx);
            assert_eq!(v.wb.calc_mode(), CalcMode::Manual);
        });
    }
}
