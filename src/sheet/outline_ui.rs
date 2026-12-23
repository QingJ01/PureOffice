//! 分组 / 分级显示 and 分类汇总 (数据 tab): the commands, the outline bars
//! beside the row and column headers (level buttons 1 … n, brackets and
//! +/-), and the 分类汇总 dialog.

use super::*;
use super::ext::XDialog;
use super::protect_ui::Guard;
use pureoffice_sheet::outline::{Group, SUBTOTAL_FUNCS, Subtotal};
use std::collections::BTreeSet;

/// Width (height) of one outline level in the bars.
pub(super) const LEVEL_W: f32 = 14.;

pub struct SubtotalDialog {
    range: (i32, i32, i32, i32),
    /// 分类字段 (a sheet column).
    by: i32,
    /// Index into [`SUBTOTAL_FUNCS`].
    func: usize,
    cols: BTreeSet<i32>,
    replace: bool,
    error: Option<SharedString>,
}

/// The size of a bar for `levels` outline levels (0 = no bar).
pub(super) fn bar_size(levels: u8) -> f32 { if levels == 0 { 0. } else { LEVEL_W * (levels as f32 + 1.) + 4. } }

impl SheetView {
    fn outline_note(&mut self, r: Result<(), String>, cx: &mut Context<Self>) {
        match r { Ok(()) => self.changed(cx), Err(e) => { self.note = Some(e.into()); cx.notify(); } }
    }

    /// Rows unless whole columns are selected (or `rows` says).
    fn outline_span(&self, rows: Option<bool>) -> (bool, i32, i32) {
        let (r1, c1, r2, c2) = self.wb.selection();
        let rows = rows.unwrap_or(!(r1 == 1 && r2 == 1_048_576 && !(c1 == 1 && c2 == 16384)));
        if rows { (true, r1, r2) } else { (false, c1, c2) }
    }

    /// 组合.
    pub fn group_selection(&mut self, rows: Option<bool>, cx: &mut Context<Self>) {
        if self.refuse(Guard::Locked, cx) || !self.settle(cx) { return }
        let (rows, a, b) = self.outline_span(rows);
        let r = self.wb.group(self.sheet(), rows, a, b);
        self.outline_note(r, cx);
    }

    /// 取消组合.
    pub fn ungroup_selection(&mut self, rows: Option<bool>, cx: &mut Context<Self>) {
        if self.refuse(Guard::Locked, cx) || !self.settle(cx) { return }
        let (rows, a, b) = self.outline_span(rows);
        let r = self.wb.ungroup(self.sheet(), rows, a, b);
        self.outline_note(r, cx);
    }

    /// 显示明细 / 隐藏明细 at the active cell: its row's group, else its column's.
    pub fn outline_detail(&mut self, show: bool, cx: &mut Context<Self>) {
        if self.refuse(Guard::Locked, cx) || !self.settle(cx) { return }
        let (r, c) = self.cursor();
        let sheet = self.sheet();
        let r = self.wb.show_detail(sheet, true, r, show).or_else(|_| self.wb.show_detail(sheet, false, c, show));
        self.outline_note(r, cx);
    }

    /// A level button: show levels before `level`.
    pub fn outline_level(&mut self, rows: bool, level: u8, cx: &mut Context<Self>) {
        if self.refuse(Guard::Locked, cx) || !self.settle(cx) { return }
        let r = self.wb.show_outline_level(self.sheet(), rows, level);
        self.outline_note(r, cx);
    }

    /// A +/- button.
    pub fn toggle_outline_group(&mut self, rows: bool, g: Group, cx: &mut Context<Self>) {
        if self.refuse(Guard::Locked, cx) || !self.settle(cx) { return }
        let sheet = self.sheet();
        let folded = self.wb.outline(sheet).is_collapsed(rows, g);
        let r = self.wb.set_group_collapsed(sheet, rows, g, !folded);
        self.outline_note(r, cx);
    }

    /// 清除分级显示.
    pub fn clear_outline(&mut self, cx: &mut Context<Self>) {
        if self.refuse(Guard::Locked, cx) || !self.settle(cx) { return }
        let r = self.wb.clear_outline(self.sheet());
        self.outline_note(r, cx);
    }

    /// 分类汇总: on the selection, or the data region around the active cell.
    pub fn open_subtotal(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        if self.dlg.is_some() || self.refuse(Guard::Locked, cx) { return }
        if !self.settle(cx) { return }
        let sheet = self.sheet();
        let (r1, c1, r2, c2) = self.wb.selection();
        let range = if (r1, c1) == (r2, c2) { self.wb.region(sheet, r1, c1) } else { (r1, c1, r2, c2) };
        if range.2 <= range.0 { self.note = Some(crate::settings::tr("请选择带标题行的数据区域。", "Select a data range with a header row.").into()); return cx.notify() }
        self.dlg = Some(Dlg::X(XDialog::Subtotal(SubtotalDialog { range, by: range.1, func: 0, cols: BTreeSet::from([range.3]), replace: true, error: None })));
        cx.notify();
    }

    pub(super) fn subtotal_dialog(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let Some(Dlg::X(XDialog::Subtotal(d))) = &self.dlg else { return div().into_any_element() };
        let tr = crate::settings::tr;
        let sheet = self.sheet();
        let (r1, c1, _, c2) = d.range;
        let header = |c: i32| { let t = self.wb.model.get_formatted_cell_value(sheet, r1, c).unwrap_or_default(); if t.is_empty() { format!("{} {}", tr("列", "Column"), pureoffice_sheet::column_name(c)) } else { t } };
        let by = div().flex().flex_wrap().gap(px(6.)).children((c1..=c2).map(|c| crate::fd::chip(("subtotal-by", c as usize), header(c), d.by == c, Family::Sheet).debug_selector(move || format!("subtotal-by-{c}"))
            .on_click(cx.listener(move |v, _, _, cx| { if let Some(Dlg::X(XDialog::Subtotal(d))) = &mut v.dlg { d.by = c; } cx.notify(); })).into_any_element()));
        let funcs = crate::fd::segments().children(SUBTOTAL_FUNCS.iter().enumerate().map(|(i, f)| crate::fd::segment(("subtotal-func", i), tr(f.1, f.2), d.func == i, Family::Sheet).debug_selector(move || format!("subtotal-func-{i}"))
            .on_click(cx.listener(move |v, _, _, cx| { if let Some(Dlg::X(XDialog::Subtotal(d))) = &mut v.dlg { d.func = i; } cx.notify(); }))));
        let cols = div().grid().grid_cols(2).gap_x(px(12.)).gap_y(px(4.)).children((c1..=c2).map(|c| crate::fd::checkbox(("subtotal-col", c as usize), header(c), d.cols.contains(&c), Family::Sheet).debug_selector(move || format!("subtotal-col-{c}"))
            .on_click(cx.listener(move |v, _, _, cx| { if let Some(Dlg::X(XDialog::Subtotal(d))) = &mut v.dlg && !d.cols.remove(&c) { d.cols.insert(c); } cx.notify(); })).into_any_element()));
        div().flex().flex_col().gap(px(10.))
            .child(crate::fd::section(tr("分类字段", "At each change in")))
            .child(by)
            .child(crate::fd::section(tr("汇总方式", "Use function")))
            .child(funcs)
            .child(crate::fd::section(tr("选定汇总项", "Add subtotal to")))
            .child(cols)
            .child(crate::fd::checkbox("subtotal-replace", tr("替换当前分类汇总", "Replace current subtotals"), d.replace, Family::Sheet).on_click(cx.listener(|v, _, _, cx| { if let Some(Dlg::X(XDialog::Subtotal(d))) = &mut v.dlg { d.replace = !d.replace; } cx.notify(); })))
            .child(div().flex().child(crate::fd::secondary("subtotal-remove", tr("全部删除", "Remove all")).debug_selector(|| "subtotal-remove".to_string()).on_click(cx.listener(|v, _, w, cx| v.remove_subtotals(w, cx)))))
            .child(crate::fd::hint(tr("先按分类字段排序，相同的值才会汇总到一起。汇总行使用 SUBTOTAL 函数，并自动建立分级显示。", "Sort by the field first so equal values sit together. Subtotal rows use SUBTOTAL and build the outline.")))
            .children(d.error.clone().map(crate::fd::error))
            .into_any_element()
    }

    pub(super) fn apply_subtotal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Dlg::X(XDialog::Subtotal(d))) = &mut self.dlg else { return };
        let f = SUBTOTAL_FUNCS[d.func];
        let tr = crate::settings::tr;
        let spec = Subtotal { by: d.by, func: f.0, cols: d.cols.iter().copied().collect(), replace: d.replace, label: tr(f.3, f.4).into(), grand: tr(f.5, f.6).into() };
        let range = d.range;
        let sheet = self.sheet();
        match self.wb.subtotal(sheet, range, &spec) {
            Ok((r1, c1, r2, c2)) => { self.wb.select((r1, c1), (r2, c2)); self.close_dlg(window, cx); self.changed(cx); }
            Err(e) => { if let Some(Dlg::X(XDialog::Subtotal(d))) = &mut self.dlg { d.error = Some(super::errors::engine(&e)); } cx.notify(); }
        }
    }

    /// 全部删除 in the dialog.
    fn remove_subtotals(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Dlg::X(XDialog::Subtotal(d))) = &self.dlg else { return };
        let range = d.range;
        match self.wb.remove_subtotals(self.sheet(), range) {
            Ok((r1, c1, r2, c2)) => { self.wb.select((r1, c1), (r2, c2)); self.close_dlg(window, cx); self.changed(cx); }
            Err(e) => { if let Some(Dlg::X(XDialog::Subtotal(d))) = &mut self.dlg { d.error = Some(e.into()); } cx.notify(); }
        }
    }

    /// The outline bar beside the row headers (`rows`) or above the column
    /// headers: brackets over each visible group and a +/- at its summary.
    pub(super) fn outline_bar(&self, rows: bool, cells: &[(i32, f32, f32)], bg: Hsla, cx: &mut Context<Self>) -> Option<AnyElement> {
        let o = self.wb.outline(self.sheet());
        let size = bar_size(o.max_level(rows));
        if size == 0. { return None }
        let ink = fluent::text_secondary();
        let mut marks: Vec<AnyElement> = vec![];
        for g in o.groups(rows) {
            let across = 4. + (g.level as f32 - 1.) * LEVEL_W + LEVEL_W / 2.;
            let folded = o.is_collapsed(rows, g);
            let inside: Vec<&(i32, f32, f32)> = cells.iter().filter(|c| g.contains(c.0)).collect();
            if !folded && let (Some(first), Some(last)) = (inside.first(), inside.last()) {
                let (a, b) = (first.1 + 2., last.1 + last.2 - 2.);
                let line = div().absolute().bg(ink);
                marks.push(if rows { line.left(px(across)).top(px(a)).w(px(1.)).h(px((b - a).max(1.))) } else { line.top(px(across)).left(px(a)).h(px(1.)).w(px((b - a).max(1.))) }.into_any_element());
            }
            let summary = o.summary(rows, g);
            let Some(&(_, at, len)) = cells.iter().find(|c| c.0 == summary) else { continue };
            let mid = at + len / 2. - 6.;
            let button = div().id((if rows { "ol-row" } else { "ol-col" }, g.start as usize * 8 + g.level as usize)).debug_selector(move || format!("outline-{}-toggle-{}-{}", if rows { "row" } else { "col" }, g.level, g.start))
                .absolute().size(px(12.)).flex().items_center().justify_center().rounded(px(2.)).border_1().border_color(ink).bg(bg).text_size(px(10.)).line_height(px(10.)).text_color(ink).cursor_pointer().hover(|d| d.bg(fluent::hover()))
                .child(if folded { "+" } else { "−" })
                .on_click(cx.listener(move |v, _, _, cx| v.toggle_outline_group(rows, g, cx)));
            marks.push(if rows { button.left(px(across - 6.)).top(px(mid)) } else { button.top(px(across - 6.)).left(px(mid)) }.into_any_element());
        }
        let bar = div().relative().overflow_hidden().bg(bg).border_color(fluent::stroke()).children(marks);
        Some(if rows { bar.w(px(size)).h_full().border_r_1() } else { bar.h(px(size)).flex_1().border_b_1() }.into_any_element())
    }

    /// The level buttons 1 … n+1 (in a row for row levels, a column for column levels).
    pub(super) fn outline_levels(&self, rows: bool, cx: &mut Context<Self>) -> Option<AnyElement> {
        let levels = self.wb.outline(self.sheet()).max_level(rows);
        if levels == 0 { return None }
        let ink = fluent::text_secondary();
        let buttons = (1..=levels + 1).map(|n| div().id((if rows { "ol-row-level" } else { "ol-col-level" }, n as usize)).debug_selector(move || format!("outline-{}-level-{n}", if rows { "row" } else { "col" }))
            .size(px(LEVEL_W - 2.)).flex().items_center().justify_center().rounded(px(2.)).border_1().border_color(fluent::stroke()).text_size(px(9.)).text_color(ink).cursor_pointer().hover(|d| d.bg(fluent::hover()))
            .child(n.to_string()).on_click(cx.listener(move |v, _, _, cx| v.outline_level(rows, n, cx))));
        let wrap = div().flex().gap(px(2.)).p(px(2.)).children(buttons);
        Some(if rows { wrap.flex_row() } else { wrap.flex_col() }.into_any_element())
    }
}

#[cfg(test)]
mod tests {
    use super::super::{Dlg, SheetView};
    use super::super::ext::XDialog;
    use gpui::Modifiers;

    fn sales() -> pureoffice_sheet::Workbook {
        let mut wb = pureoffice_sheet::Workbook::new("Outline");
        let rows = [["地区", "产品", "金额"], ["东", "甲", "10"], ["东", "乙", "20"], ["西", "甲", "5"], ["西", "乙", "7"]];
        wb.fill(0, &rows.iter().map(|r| r.iter().map(|s| s.to_string()).collect()).collect::<Vec<_>>()).unwrap();
        wb
    }

    fn click(cx: &mut gpui::VisualTestContext, selector: &'static str) {
        cx.update(|window, app| window.draw(app).clear());
        let b = cx.debug_bounds(selector).unwrap_or_else(|| panic!("{selector} is not on screen"));
        cx.simulate_click(b.center(), Modifiers::default());
        cx.update(|window, app| window.draw(app).clear());
    }

    #[gpui::test]
    fn subtotal_dialog_builds_rows_and_the_outline_bar_folds_them(cx: &mut gpui::TestAppContext) {
        cx.update(crate::input::bind_keys);
        cx.update(super::super::bind_keys);
        let (view, cx) = cx.add_window_view(|window, cx| SheetView::build(sales(), None, "Outline".into(), window, cx));
        cx.simulate_resize(gpui::size(gpui::px(1200.), gpui::px(800.)));
        cx.update(|window, app| view.update(app, |v, cx| { v.wb.select((2, 1), (2, 1)); v.open_subtotal(window, cx); }));
        view.update(cx, |v, _| { let Some(Dlg::X(XDialog::Subtotal(d))) = &v.dlg else { panic!("no dialog") }; assert_eq!(d.range, (1, 1, 5, 3)); });
        click(cx, "subtotal-func-0");
        click(cx, "sheet-dialog-confirm");
        view.update(cx, |v, _| {
            assert!(v.dlg.is_none());
            assert_eq!(v.wb.model.get_cell_content(0, 4, 3).unwrap(), "=SUBTOTAL(9,C2:C3)");
            assert_eq!(v.wb.outline(0).max_level(true), 2);
        });
        // The level-2 button folds the details; the +/- of 东 brings them back.
        click(cx, "outline-row-level-2");
        view.update(cx, |v, _| assert!(v.wb.model.get_model().is_row_hidden(0, 2).unwrap() && v.wb.model.get_model().is_row_hidden(0, 6).unwrap()));
        click(cx, "outline-row-toggle-2-2");
        view.update(cx, |v, cx| {
            assert!(!v.wb.model.get_model().is_row_hidden(0, 2).unwrap() && v.wb.model.get_model().is_row_hidden(0, 6).unwrap());
            v.undo(cx);
            assert!(v.wb.model.get_model().is_row_hidden(0, 2).unwrap());
            v.undo(cx); v.undo(cx);
            assert_eq!(v.wb.model.get_cell_content(0, 4, 3).unwrap(), "5");
            assert!(v.wb.outline(0).is_empty());
            v.redo(cx);
            assert_eq!(v.wb.outline(0).max_level(true), 2);
        });
        // 全部删除 from the dialog.
        cx.update(|window, app| view.update(app, |v, cx| { v.wb.select((1, 1), (8, 3)); v.open_subtotal(window, cx); }));
        click(cx, "subtotal-remove");
        view.update(cx, |v, _| { assert!(v.dlg.is_none()); assert!(v.wb.outline(0).is_empty()); assert_eq!(v.wb.model.get_cell_content(0, 4, 3).unwrap(), "5"); });
    }

    #[gpui::test]
    fn group_commands_follow_whole_columns_and_protection(cx: &mut gpui::TestAppContext) {
        cx.update(crate::input::bind_keys);
        cx.update(super::super::bind_keys);
        let (view, cx) = cx.add_window_view(|window, cx| SheetView::build(sales(), None, "Outline".into(), window, cx));
        view.update(cx, |v, cx| {
            v.wb.select((2, 1), (3, 2));
            v.group_selection(None, cx);
            assert_eq!(v.wb.outline(0).level(true, 2), 1);
            v.wb.select((1, 2), (1_048_576, 3));
            v.group_selection(None, cx);
            assert_eq!(v.wb.outline(0).level(false, 3), 1);
            v.wb.select((3, 1), (3, 1));
            v.outline_detail(false, cx);
            assert!(v.wb.model.get_model().is_row_hidden(0, 2).unwrap());
            v.outline_detail(true, cx);
            assert!(!v.wb.model.get_model().is_row_hidden(0, 2).unwrap());
            v.wb.protect_sheet(0, "", pureoffice_sheet::protection::SheetProtection::new("").protected);
            v.clear_outline(cx);
            assert!(!v.wb.outline(0).is_empty() && v.note.is_some());
            v.wb.unprotect_sheet(0, "");
            v.note = None;
            v.ungroup_selection(Some(false), cx);
            assert!(v.note.is_some());
            v.wb.select((2, 1), (2, 1));
            v.ungroup_selection(None, cx);
            assert_eq!(v.wb.outline(0).level(true, 2), 0);
            v.clear_outline(cx);
            assert!(v.wb.outline(0).is_empty());
        });
        cx.update(|window, app| window.draw(app).clear());
    }
}
