//! 套用表格格式 / 插入表格 and the 表设计 tab, plus the 单元格样式
//! gallery (IronCalc's built-in named styles under their 中文 names).

use super::*;
use super::ext::XDialog;
use super::protect_ui::Guard;
use pureoffice_sheet::tables::TableFlag;

pub struct TableDialog {
    range: Entity<TextField>,
    header: bool,
    style: &'static str,
    /// 调整表格大小 of this table instead of a new one.
    resize: Option<usize>,
    error: Option<SharedString>,
}

/// 单元格样式: IronCalc's built-in names with their 中文 names.
pub const CELL_STYLES: [(&str, &str); 25] = [
    ("Normal", "常规"), ("Good", "好"), ("Bad", "差"), ("Neutral", "适中"),
    ("Title", "标题"), ("Heading 1", "标题 1"), ("Heading 2", "标题 2"), ("Heading 3", "标题 3"), ("Heading 4", "标题 4"), ("Total", "汇总"),
    ("Input", "输入"), ("Output", "输出"), ("Calculation", "计算"), ("Check Cell", "检查单元格"), ("Linked Cell", "链接单元格"),
    ("Note", "注释"), ("Warning Text", "警告文本"), ("Explanatory Text", "解释性文本"),
    ("20% - Accent1", "20% - 着色 1"), ("40% - Accent1", "40% - 着色 1"), ("60% - Accent1", "60% - 着色 1"), ("Accent1", "着色 1"),
    ("Comma", "千位分隔"), ("Currency", "货币"), ("Percent", "百分比"),
];

fn plain_ref(text: &str) -> Option<(i32, i32, i32, i32)> {
    let t = text.rsplit('!').next()?.replace('$', "");
    let t = t.trim();
    pureoffice_sheet::autofilter::ref_range(t).or_else(|| pureoffice_sheet::autofilter::cell_ref(t).map(|(r, c)| (r, c, r, c)))
}

impl SheetView {
    /// The table under the active cell.
    pub fn current_table(&self) -> Option<usize> { let (r, c) = self.cursor(); self.wb.table_at(self.sheet(), r, c) }

    /// 插入表格 (and 套用表格格式 outside a table): the 创建表 dialog on the
    /// selection or the data region around the active cell.
    pub fn open_table(&mut self, style: Option<&'static str>, window: &mut Window, cx: &mut Context<Self>) {
        if self.dlg.is_some() || self.refuse(Guard::Locked, cx) { return }
        if !self.settle(cx) { return }
        if let (Some(i), Some(style)) = (self.current_table(), style) { self.wb.set_table_style(i, Some(style)); return self.changed(cx) }
        let sheet = self.sheet();
        let (r1, c1, r2, c2) = self.wb.selection();
        let (a, b, c, d) = if (r1, c1) == (r2, c2) { self.wb.region(sheet, r1, c1) } else { (r1, c1, r2, c2) };
        let text = format!("${}${a}:${}${c}", pureoffice_sheet::column_name(b), pureoffice_sheet::column_name(d));
        let range = self.x_field("$A$1:$D$10", &text, window, cx);
        window.focus(&range.focus_handle(cx));
        self.dlg = Some(Dlg::X(XDialog::Table(TableDialog { range, header: true, style: style.unwrap_or("TableStyleMedium2"), resize: None, error: None })));
        cx.notify();
    }

    pub fn open_table_resize(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.current_table().is_none() || self.dlg.is_some() || self.refuse(Guard::Locked, cx) || !self.settle(cx) { return }
        let Some(i) = self.current_table() else { return };
        let (a, b, c, d) = self.wb.x.tables[i].range;
        let range = self.x_field("$A$1:$D$10", &format!("${}${a}:${}${c}", pureoffice_sheet::column_name(b), pureoffice_sheet::column_name(d)), window, cx);
        window.focus(&range.focus_handle(cx));
        self.dlg = Some(Dlg::X(XDialog::Table(TableDialog { range, header: true, style: "", resize: Some(i), error: None })));
        cx.notify();
    }

    pub(super) fn table_dialog(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let Some(Dlg::X(XDialog::Table(d))) = &self.dlg else { return div().into_any_element() };
        let tr = crate::settings::tr;
        div().flex().flex_col().gap(px(10.))
            .child(crate::fd::field(if d.resize.is_some() { tr("为表选择新的数据区域", "Select the new data range for the table") } else { tr("表数据的来源", "Where is the data for your table?") }, crate::fd::input(&d.range)))
            .when(d.resize.is_none(), |b| b.child(crate::fd::checkbox("table-header", tr("表包含标题", "My table has headers"), d.header, Family::Sheet).on_click(cx.listener(|v, _, _, cx| { if let Some(Dlg::X(XDialog::Table(d))) = &mut v.dlg { d.header = !d.header; } cx.notify(); }))))
            .children(d.error.clone().map(crate::fd::error))
            .into_any_element()
    }

    pub(super) fn apply_table(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Dlg::X(XDialog::Table(d))) = &self.dlg else { return };
        let text = d.range.read(cx).text.clone();
        let (header, style, resize) = (d.header, d.style, d.resize);
        let tr = crate::settings::tr;
        let result = match plain_ref(&text) {
            None => Err(tr("请输入有效的区域，例如 $A$1:$D$10。", "Enter a valid range such as $A$1:$D$10.").to_string()),
            Some(range) => match resize {
                Some(i) => self.wb.resize_table(i, range),
                None => self.wb.create_table(self.sheet(), range, header, style, tr("表", "Table"), tr("列", "Column")).map(|_| ()),
            },
        };
        match result {
            Ok(()) => { self.close_dlg(window, cx); self.changed(cx); }
            Err(e) => { if let Some(Dlg::X(XDialog::Table(d))) = &mut self.dlg { d.error = Some(super::errors::engine(&e)); } cx.notify(); }
        }
    }

    /// A 表设计 check box.
    pub fn table_flag(&mut self, flag: TableFlag, cx: &mut Context<Self>) {
        if self.current_table().is_none() || self.refuse(Guard::Locked, cx) || !self.settle(cx) { return }
        let Some(i) = self.current_table() else { return };
        let t = &self.wb.x.tables[i];
        let on = !match flag { TableFlag::Totals => t.totals, TableFlag::RowStripes => t.row_stripes, TableFlag::ColStripes => t.col_stripes, TableFlag::FirstCol => t.first_col, TableFlag::LastCol => t.last_col, TableFlag::Filter => t.filter.is_some() };
        match self.wb.set_table_flag(i, flag, on, crate::settings::tr("汇总", "Total")) {
            Ok(()) => self.changed(cx),
            Err(e) => { self.note = Some(super::errors::engine(&e)); cx.notify(); }
        }
    }

    pub fn table_flag_on(&self, flag: TableFlag) -> bool {
        self.current_table().map(|i| &self.wb.x.tables[i]).is_some_and(|t| match flag { TableFlag::Totals => t.totals, TableFlag::RowStripes => t.row_stripes, TableFlag::ColStripes => t.col_stripes, TableFlag::FirstCol => t.first_col, TableFlag::LastCol => t.last_col, TableFlag::Filter => t.filter.is_some() })
    }

    /// 转换为区域.
    pub fn convert_table(&mut self, cx: &mut Context<Self>) {
        if self.current_table().is_none() || self.refuse(Guard::Locked, cx) || !self.settle(cx) { return }
        let Some(i) = self.current_table() else { return };
        match self.wb.convert_table_to_range(i) {
            Ok(()) => self.changed(cx),
            Err(e) => { self.note = Some(e.into()); cx.notify(); }
        }
    }

    /// 单元格样式.
    pub fn apply_cell_style(&mut self, name: &str, cx: &mut Context<Self>) {
        if self.refuse(Guard::Format, cx) { return }
        self.commit(cx);
        match self.wb.model.on_apply_named_style(name) {
            Ok(()) => self.changed(cx),
            Err(e) => { self.note = Some(e.into()); cx.notify(); }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::{Dlg, SheetView};
    use super::super::ext::XDialog;
    use gpui::Modifiers;
    use pureoffice_sheet::tables::TableFlag;

    fn data() -> pureoffice_sheet::Workbook {
        let mut wb = pureoffice_sheet::Workbook::new("Tables");
        let rows = [["地区", "金额"], ["东", "10"], ["西", "20"], ["北", "5"]];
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
    fn create_table_style_totals_filter_and_typing_below(cx: &mut gpui::TestAppContext) {
        cx.update(crate::input::bind_keys);
        cx.update(super::super::bind_keys);
        let (view, cx) = cx.add_window_view(|window, cx| SheetView::build(data(), None, "Tables".into(), window, cx));
        cx.simulate_resize(gpui::size(gpui::px(1200.), gpui::px(800.)));
        cx.update(|window, app| view.update(app, |v, cx| { v.wb.select((2, 1), (2, 1)); v.open_table(Some("TableStyleMedium4"), window, cx); }));
        view.update(cx, |v, cx| { let Some(Dlg::X(XDialog::Table(d))) = &v.dlg else { panic!("no dialog") }; assert_eq!(d.range.read(cx).text, "$A$1:$B$4"); });
        click(cx, "sheet-dialog-confirm");
        view.update(cx, |v, cx| {
            assert!(v.dlg.is_none());
            let t = &v.wb.x.tables[0];
            assert_eq!((t.name.as_str(), t.range, t.style.as_deref()), (crate::settings::tr("表1", "Table1"), (1, 1, 4, 2), Some("TableStyleMedium4")));
            assert!(v.wb.table_paint(0, 1, 1).unwrap().fill.is_some());
            v.table_flag(TableFlag::Totals, cx);
            assert_eq!(v.wb.model.get_formatted_cell_value(0, 5, 2).unwrap(), "35");
            assert!(v.table_flag_on(TableFlag::Totals));
            v.undo(cx);
            assert!(!v.wb.x.tables[0].totals && v.wb.model.get_cell_content(0, 5, 2).unwrap().is_empty());
        });
        // The header's filter arrow opens the menu for the table's own filter.
        click(cx, "table-arrow-1-2");
        view.update(cx, |v, cx| {
            assert_eq!((v.filter_menu, v.wb.filter_table.as_deref()), (Some(2), Some(crate::settings::tr("表1", "Table1"))));
            v.filter_menu = None;
            v.filter_values(1, Some(["西".to_string()].into_iter().collect()), cx);
            assert!(v.wb.model.get_model().is_row_hidden(0, 2).unwrap() && !v.wb.model.get_model().is_row_hidden(0, 3).unwrap());
            assert!(v.wb.auto_filter(0).is_none());
        });
        // Typing right under the table grows it.
        cx.update(|window, app| view.update(app, |v, cx| { v.wb.select((5, 1), (5, 1)); v.begin_edit(window, cx); v.field.update(cx, |f, cx| f.set_text("南", cx)); v.commit(cx); }));
        view.update(cx, |v, cx| {
            assert_eq!(v.wb.x.tables[0].range, (1, 1, 5, 2));
            v.convert_table(cx);
            assert!(v.wb.x.tables.is_empty());
            assert!(v.wb.model.get_cell_style(0, 1, 1).unwrap().font.b);
        });
    }

    /// What is being typed goes into its record before the table's rows move.
    #[gpui::test]
    fn table_commands_put_in_what_is_being_typed_first(cx: &mut gpui::TestAppContext) {
        cx.update(crate::input::bind_keys);
        cx.update(super::super::bind_keys);
        let mut wb = data();
        let i = wb.create_table(0, (1, 1, 4, 2), true, "TableStyleMedium2", "表", "列").unwrap();
        wb.set_table_flag(i, TableFlag::Totals, true, "汇总").unwrap();
        let (view, cx) = cx.add_window_view(|window, cx| SheetView::build(wb, None, "Tables".into(), window, cx));
        cx.simulate_resize(gpui::size(gpui::px(1200.), gpui::px(800.)));
        fn draft(v: &mut SheetView, (r, c): (i32, i32), text: &str, window: &mut gpui::Window, cx: &mut gpui::Context<SheetView>) {
            v.wb.select((r, c), (r, c));
            v.begin_edit(window, cx);
            v.field.update(cx, |f, cx| f.set_text(text, cx));
        }
        let at = |v: &SheetView, r: i32, c: i32| v.wb.model.get_formatted_cell_value(0, r, c).unwrap();
        // 调整表格大小: the totals go to row 3, the record that was there below them.
        cx.update(|window, app| view.update(app, |v, cx| { draft(v, (3, 2), "99", window, cx); v.open_table_resize(window, cx); }));
        view.update(cx, |v, cx| {
            assert_eq!((v.mode, at(v, 3, 2)), (super::super::Mode::Ready, "99".to_string()));
            let Some(Dlg::X(XDialog::Table(d))) = &v.dlg else { panic!("no dialog") };
            d.range.clone().update(cx, |f, cx| f.set_text("$A$1:$B$3", cx));
        });
        click(cx, "sheet-dialog-confirm");
        view.update(cx, |v, cx| {
            assert!(v.dlg.is_none());
            v.commit(cx);
            assert_eq!((v.wb.x.tables[0].range, at(v, 3, 2), at(v, 4, 1), at(v, 4, 2)), ((1, 1, 3, 2), "10".into(), "西".into(), "99".into()));
        });
        // 汇总行 taken off: a label typed there goes with it, not into a record of its own.
        cx.update(|window, app| view.update(app, |v, cx| { draft(v, (3, 1), "合计", window, cx); v.table_flag(TableFlag::Totals, cx); v.commit(cx); }));
        view.update(cx, |v, _| assert_eq!((v.wb.x.tables[0].range, v.wb.x.tables[0].totals, at(v, 3, 1)), ((1, 1, 2, 2), false, String::new())));
        // 数据验证 asks about what was typed: the command waits.
        let rule = pureoffice_sheet::DataValidation { kind: pureoffice_sheet::DvKind::Whole, formula1: Some("1".into()), formula2: Some("9".into()), sqref: "B2".into(), show_error: true, error_style: pureoffice_sheet::DvErrorStyle::Warning, ..Default::default() };
        view.update(cx, |v, _| v.wb.dv_add(0, rule).unwrap());
        cx.update(|window, app| view.update(app, |v, cx| { draft(v, (2, 2), "50", window, cx); v.open_table_resize(window, cx); }));
        view.update(cx, |v, _| assert!(matches!(v.dlg, Some(Dlg::ValidationAlert(_)))));
    }

    /// 合并居中 leaves a table alone, and works beside it.
    #[gpui::test]
    fn cells_of_a_table_are_not_merged(cx: &mut gpui::TestAppContext) {
        cx.update(crate::input::bind_keys);
        cx.update(super::super::bind_keys);
        let mut wb = data();
        wb.create_table(0, (1, 1, 4, 2), true, "TableStyleMedium2", "表", "列").unwrap();
        let (view, cx) = cx.add_window_view(|window, cx| SheetView::build(wb, None, "Tables".into(), window, cx));
        view.update(cx, |v, cx| {
            for (to, merged) in [((5, 2), 0), ((6, 4), 1)] {
                v.note = None;
                v.wb.select((if merged == 0 { 4 } else { 6 }, 1), to);
                v.merge_center(cx);
                assert_eq!(v.wb.model.get_merged_cells(0).unwrap().len(), merged);
                assert_eq!(v.note, (merged == 0).then(|| super::super::errors::engine(pureoffice_sheet::tables::MERGED)));
            }
        });
    }

    #[gpui::test]
    fn cell_styles_apply_named_styles(cx: &mut gpui::TestAppContext) {
        cx.update(crate::input::bind_keys);
        cx.update(super::super::bind_keys);
        let (view, cx) = cx.add_window_view(|window, cx| SheetView::build(data(), None, "Tables".into(), window, cx));
        view.update(cx, |v, cx| {
            assert!(super::CELL_STYLES.iter().all(|(n, _)| v.wb.model.get_builtin_named_styles().iter().any(|(b, _)| b == n)), "every gallery entry is a built-in");
            v.wb.select((2, 2), (3, 2));
            v.apply_cell_style("Bad", cx);
            let st = v.wb.model.get_cell_style(0, 3, 2).unwrap();
            assert_eq!(v.wb.model.resolve_color(&st.fill.color), "#FFC7CE");
            v.wb.protect_sheet(0, "", pureoffice_sheet::protection::SheetProtection::new("").protected);
            v.wb.select((4, 2), (4, 2));
            v.apply_cell_style("Good", cx);
            assert_eq!(v.wb.model.get_cell_style(0, 4, 2).unwrap().fill.color, pureoffice_sheet::calc::types::Color::None);
        });
    }
}
