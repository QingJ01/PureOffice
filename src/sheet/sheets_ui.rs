//! 工作表标签 (移动或复制 / 标签颜色 / 隐藏 / 取消隐藏, the tab context
//! menu) and 行高 / 列宽 (exact sizes and 最适合的行高 / 列宽).

use super::*;
use calc::types::Style;

/// 行高 (pt) or 列宽 (characters), as Excel files store them.
pub struct SizeDialog {
    pub rows: bool,
    pub value: Entity<TextField>,
    pub error: Option<SharedString>,
}

/// 移动或复制工作表: put `sheet` before the sheet at `before` (`len`: last).
pub struct MoveSheetDialog {
    pub sheet: u32,
    pub before: usize,
    pub copy: bool,
}

/// 取消隐藏: the hidden sheets and the chosen one.
pub struct UnhideDialog {
    pub sheets: Vec<(u32, String)>,
    pub chosen: usize,
}

/// Rows (or columns) a size command covers: the selection, with a whole
/// column (row) pick cut to the used range.
fn span(lo: i32, hi: i32, used: i32, last: i32) -> (i32, i32) {
    (lo, if hi >= last { used.max(lo) } else { hi })
}

/// 最适合的列宽: (column, width px) for every column of `cols` with text
/// in `rows`; `measure` gives a text's width at the cell's font.
pub(crate) fn fit_columns(wb: &Workbook, sheet: u32, cols: (i32, i32), rows: (i32, i32), mut measure: impl FnMut(&Style, &str) -> f32) -> Vec<(i32, f64)> {
    let merged = wb.model.get_merged_cells(sheet).unwrap_or_default();
    (cols.0..=cols.1).filter_map(|c| {
        let widest = (rows.0..=rows.1).filter(|&r| !merged.iter().any(|m| r >= m.row && r <= m.last_row() && c >= m.column && c <= m.last_column() && m.width > 1)).filter_map(|r| {
            let text = wb.model.get_formatted_cell_value(sheet, r, c).ok().filter(|t| !t.is_empty())?;
            let style = wb.model.get_cell_style(sheet, r, c).unwrap_or_default();
            text.split('\n').map(|line| measure(&style, line)).reduce(f32::max)
        }).reduce(f32::max)?;
        Some((c, ((widest + 10.).ceil() as f64).min(255. * calc::COLUMN_WIDTH_FACTOR)))
    }).collect()
}

/// 最适合的行高: (row, height px) for every row of `rows` with text in
/// `cols`, never below the default height.
pub(crate) fn fit_rows(wb: &Workbook, sheet: u32, rows: (i32, i32), cols: (i32, i32), mut measure: impl FnMut(&Style, &str) -> f32) -> Vec<(i32, f64)> {
    (rows.0..=rows.1).filter_map(|r| {
        let tallest = (cols.0..=cols.1).filter_map(|c| {
            let text = wb.model.get_formatted_cell_value(sheet, r, c).ok().filter(|t| !t.is_empty())?;
            let style = wb.model.get_cell_style(sheet, r, c).unwrap_or_default();
            let size = text::font_px(style.font.sz);
            let line = (size + 4.).round();
            let n = if style.alignment.as_ref().is_some_and(|a| a.wrap_text) {
                let width = wb.model.get_column_width(sheet, c).unwrap_or(DEF_COL_W) as f32 - 6.;
                text::wrapped_layout(&text, width, 0., line, 1., style.alignment.as_ref(), |s| measure(&style, s)).lines.len().max(1)
            } else { 1 };
            Some(n as f32 * line + 7.)
        }).reduce(f32::max)?;
        Some((r, (tallest.ceil() as f64).clamp(DEF_ROW_H, 409. * calc::ROW_HEIGHT_FACTOR)))
    }).collect()
}

impl SheetView {
    // ---- 行高 / 列宽 ----

    /// A protected sheet may forbid 设置行格式 / 设置列格式: every route to a
    /// size (the 格式 menu included) asks here.
    fn refuse_size(&mut self, rows: bool, cx: &mut Context<Self>) -> bool {
        self.refuse(if rows { super::protect_ui::Guard::FormatRows } else { super::protect_ui::Guard::FormatCols }, cx)
    }

    fn size_spans(&self) -> ((i32, i32), (i32, i32)) {
        let (r1, c1, r2, c2) = self.wb.selection();
        let (ur, uc) = self.wb.used(self.sheet());
        (span(r1, r2, ur, 1_048_576), span(c1, c2, uc, 16_384))
    }

    /// 行高… / 列宽…, seeded with the active row's (column's) size.
    pub fn open_size(&mut self, rows: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.dlg.is_some() || self.refuse_size(rows, cx) { return }
        if !self.settle(cx) { return }
        let (r, c) = self.cursor();
        let sheet = self.sheet();
        let current = if rows { self.wb.model.get_row_height(sheet, r).unwrap_or(DEF_ROW_H) / calc::ROW_HEIGHT_FACTOR } else { self.wb.model.get_column_width(sheet, c).unwrap_or(DEF_COL_W) / calc::COLUMN_WIDTH_FACTOR };
        let value = cx.new(|cx| { let mut f = TextField::new("", cx); f.set_text(&fmt_num((current * 100.).round() / 100.), cx); f.select_all_text(cx); f });
        self._subs.push(cx.subscribe_in(&value, window, |v, _, ev: &TextFieldEvent, w, cx| match ev {
            TextFieldEvent::Submit => v.apply_size(w, cx),
            TextFieldEvent::Cancel => v.close_dlg(w, cx),
            TextFieldEvent::Changed => { if let Some(Dlg::Size(d)) = &mut v.dlg { d.error = None; } cx.notify(); }
            _ => {}
        }));
        self.dlg = Some(Dlg::Size(SizeDialog { rows, value: value.clone(), error: None }));
        window.focus(&value.focus_handle(cx));
        cx.notify();
    }

    pub(super) fn apply_size(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Dlg::Size(d)) = &self.dlg else { return };
        let rows = d.rows;
        let max = if rows { 409. } else { 255. };
        let Some(v) = d.value.read(cx).text.trim().parse::<f64>().ok().filter(|v| *v > 0. && *v <= max) else {
            if let Some(Dlg::Size(d)) = &mut self.dlg { d.error = Some(if rows { crate::settings::tr("行高应在 0 到 409 磅之间。", "Row height must be between 0 and 409 points.") } else { crate::settings::tr("列宽应在 0 到 255 个字符之间。", "Column width must be between 0 and 255 characters.") }.into()); }
            cx.notify();
            return;
        };
        if self.refuse_size(rows, cx) { return }
        let sheet = self.sheet();
        let ((r1, r2), (c1, c2)) = self.size_spans();
        let result = if rows { self.wb.model.set_rows_height(sheet, r1, r2, v * calc::ROW_HEIGHT_FACTOR) } else { self.wb.model.set_columns_width(sheet, c1, c2, v * calc::COLUMN_WIDTH_FACTOR) };
        self.close_dlg(window, cx);
        match result { Ok(()) => self.changed(cx), Err(e) => { self.note = Some(e.into()); cx.notify(); } }
    }

    /// 最适合的列宽 / 行高 for the selection.
    pub fn autofit(&mut self, rows: bool, window: &Window, cx: &mut Context<Self>) {
        if self.refuse_size(rows, cx) { return }
        self.commit(cx);
        let sheet = self.sheet();
        let ((r1, r2), (c1, c2)) = self.size_spans();
        let (ur, uc) = self.wb.used(sheet);
        let base = window.text_style();
        let system = window.text_system().clone();
        let measure = |style: &Style, s: &str| {
            let mut spec = base.clone();
            if style.font.b { spec.font_weight = FontWeight::BOLD; }
            if style.font.i { spec.font_style = FontStyle::Italic; }
            spec.font_family = text::font_family(&style.font.name).into();
            f32::from(system.shape_line(s.to_owned().into(), px(text::font_px(style.font.sz)), &[spec.to_run(s.len())], None).width)
        };
        let sizes = if rows { fit_rows(&self.wb, sheet, (r1, r2.min(ur.max(r1))), (1, uc.max(1)), measure) } else { fit_columns(&self.wb, sheet, (c1, c2.min(uc.max(c1))), (r1, r2.min(ur.max(r1))), measure) };
        if sizes.is_empty() { return }
        let mut result = Ok(());
        for (i, px) in sizes {
            if result.is_ok() { result = if rows { self.wb.model.set_rows_height(sheet, i, i, px) } else { self.wb.model.set_columns_width(sheet, i, i, px) }; }
        }
        if let Err(e) = result { self.note = Some(e.into()); }
        self.changed(cx);
    }

    pub(super) fn size_dialog(&self, _cx: &mut Context<Self>) -> AnyElement {
        let Some(Dlg::Size(d)) = &self.dlg else { return div().into_any_element() };
        let tr = crate::settings::tr;
        let (label, unit) = if d.rows { (tr("行高", "Row height"), "pt") } else { (tr("列宽", "Column width"), tr("字符", "chars")) };
        div().flex().flex_col().gap(px(10.))
            .child(crate::fd::row(label, 64., crate::fd::input_unit(&d.value, unit).w(px(140.))))
            .when_some(d.error.clone(), |e, error| e.child(crate::fd::error(error)))
            .into_any_element()
    }

    // ---- 工作表 ----

    pub fn hide_sheet(&mut self, sheet: u32, cx: &mut Context<Self>) {
        if self.refuse(super::protect_ui::Guard::Structure, cx) { return; }
        self.commit(cx);
        match self.wb.hide_sheet(sheet) {
            Ok(()) => {
                if let Some(&next) = self.wb.visible_sheets().iter().find(|&&s| s > sheet).or(self.wb.visible_sheets().last()) { let _ = self.wb.model.set_selected_sheet(next); }
                self.chart_index = None;
                let (_, r, c) = self.wb.model.get_selected_cell();
                self.anchor = (r, c);
                self.changed(cx);
            }
            Err(e) => { self.note = Some(errors::tool(&e)); cx.notify(); }
        }
    }

    pub fn open_unhide(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.refuse(super::protect_ui::Guard::Structure, cx) { return; }
        if self.dlg.is_some() { return }
        let sheets = self.wb.hidden_sheets();
        if sheets.is_empty() { self.note = Some(crate::settings::tr("没有隐藏的工作表", "No hidden sheets").into()); cx.notify(); return; }
        if !self.settle(cx) { return }
        self.dlg = Some(Dlg::Unhide(UnhideDialog { sheets, chosen: 0 }));
        window.focus(&self.field.focus_handle(cx));
        cx.notify();
    }

    pub(super) fn apply_unhide(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Dlg::Unhide(d)) = &self.dlg else { return };
        let Some(&(sheet, _)) = d.sheets.get(d.chosen) else { return };
        self.close_dlg(window, cx);
        match self.wb.unhide_sheet(sheet) {
            Ok(()) => { self.chart_index = None; let (_, r, c) = self.wb.model.get_selected_cell(); self.anchor = (r, c); self.changed(cx) }
            Err(e) => { self.note = Some(errors::tool(&e)); cx.notify(); }
        }
    }

    pub(super) fn unhide_dialog(&self, cx: &mut Context<Self>) -> AnyElement {
        let Some(Dlg::Unhide(d)) = &self.dlg else { return div().into_any_element() };
        let rows = d.sheets.iter().enumerate().map(|(i, (_, name))| {
            let on = i == d.chosen;
            div().id(("unhide", i)).h(px(28.)).px(px(8.)).flex().items_center().rounded(px(3.)).text_size(px(13.)).cursor_pointer()
                .when(on, |e| e.bg(fluent::accent_soft(Family::Sheet)).text_color(fluent::accent(Family::Sheet)))
                .when(!on, |e| e.hover(|e| e.bg(fluent::hover())))
                .on_click(cx.listener(move |v, ev: &ClickEvent, w, cx| {
                    if let Some(Dlg::Unhide(d)) = &mut v.dlg { d.chosen = i; }
                    if ev.click_count() >= 2 { v.apply_unhide(w, cx) } else { cx.notify() }
                }))
                .child(name.clone()).into_any_element()
        }).collect::<Vec<_>>();
        crate::fd::field(crate::settings::tr("取消隐藏工作表", "Unhide sheet"), div().id("unhide-list").max_h(px(220.)).overflow_y_scroll().border_1().border_color(fluent::divider()).rounded(px(4.)).p(px(2.)).children(rows)).into_any_element()
    }

    pub fn open_move_sheet(&mut self, sheet: u32, window: &mut Window, cx: &mut Context<Self>) {
        if self.refuse(super::protect_ui::Guard::Structure, cx) { return; }
        if self.dlg.is_some() { return }
        if !self.settle(cx) { return }
        let before = (sheet as usize + 1).min(self.wb.sheet_names().len());
        self.dlg = Some(Dlg::MoveSheet(MoveSheetDialog { sheet, before, copy: false }));
        window.focus(&self.field.focus_handle(cx));
        cx.notify();
    }

    pub(super) fn apply_move_sheet(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Dlg::MoveSheet(d)) = &self.dlg else { return };
        let (sheet, before, copy) = (d.sheet, d.before as u32, d.copy);
        self.close_dlg(window, cx);
        let result = if copy {
            self.wb.copy_sheet(sheet, Some(before)).map(|_| ())
        } else {
            // `before` counts the sheet itself while it is still in place.
            let to = if before > sheet { before - 1 } else { before };
            if to == sheet { return }
            self.wb.move_sheet(sheet, to).and_then(|_| self.wb.model.set_selected_sheet(to))
        };
        match result {
            Ok(()) => { self.chart_index = None; let (_, r, c) = self.wb.model.get_selected_cell(); self.anchor = (r, c); self.changed(cx) }
            Err(e) => { self.note = Some(errors::tool(&e)); cx.notify(); }
        }
    }

    pub(super) fn move_sheet_dialog(&self, cx: &mut Context<Self>) -> AnyElement {
        let Some(Dlg::MoveSheet(d)) = &self.dlg else { return div().into_any_element() };
        let tr = crate::settings::tr;
        let names = self.wb.sheet_names();
        let n = names.len();
        let rows = names.into_iter().map(Some).chain([None]).enumerate().map(|(i, name)| {
            let on = i == d.before;
            let label: SharedString = match name { Some(n) => n.into(), None => tr("（移至最后）", "(move to end)").into() };
            div().id(("move-before", i)).h(px(28.)).px(px(8.)).flex().items_center().rounded(px(3.)).text_size(px(13.)).cursor_pointer()
                .when(on, |e| e.bg(fluent::accent_soft(Family::Sheet)).text_color(fluent::accent(Family::Sheet)))
                .when(!on, |e| e.hover(|e| e.bg(fluent::hover())))
                .when(i < n && !self.wb.sheet_visible(i as u32), |e| e.text_color(fluent::text_secondary()))
                .on_click(cx.listener(move |v, _, _, cx| { if let Some(Dlg::MoveSheet(d)) = &mut v.dlg { d.before = i; } cx.notify(); }))
                .child(label).into_any_element()
        }).collect::<Vec<_>>();
        div().flex().flex_col().gap(px(10.))
            .child(crate::fd::field(tr("下列选定工作表之前", "Before sheet"), div().id("move-list").max_h(px(220.)).overflow_y_scroll().border_1().border_color(fluent::divider()).rounded(px(4.)).p(px(2.)).children(rows)))
            .child(crate::fd::checkbox("move-copy", tr("建立副本", "Create a copy"), d.copy, Family::Sheet).on_click(cx.listener(|v, _, _, cx| { if let Some(Dlg::MoveSheet(d)) = &mut v.dlg { d.copy = !d.copy; } cx.notify(); })))
            .into_any_element()
    }

    pub fn set_tab_color(&mut self, sheet: u32, color: Option<u32>, cx: &mut Context<Self>) {
        if self.refuse(super::protect_ui::Guard::Structure, cx) { return; }
        self.tab_menu = None;
        match self.wb.set_tab_color(sheet, color) { Ok(()) => self.changed(cx), Err(e) => { self.note = Some(e.into()); cx.notify(); } }
    }

    /// Right-click menu of a sheet tab, opening upward from `at`.
    pub(super) fn tab_menu_el(&mut self, sheet: u32, at: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let tr = crate::settings::tr;
        let vp = window.viewport_size();
        let group: SharedString = "tab-menu".into();
        let close = |v: &mut Self, cx: &mut Context<Self>| { v.tab_menu = None; cx.notify(); };
        let backdrop = deferred(anchored().position_mode(AnchoredPositionMode::Window).position(point(px(0.), px(0.))).child(
            div().id("tab-menu-backdrop").occlude().w(vp.width).h(vp.height).on_mouse_down(MouseButton::Left, cx.listener(move |v, _, _, cx| close(v, cx))).on_mouse_down(MouseButton::Right, cx.listener(move |v, _, _, cx| close(v, cx))),
        )).with_priority(1);
        let visible = self.wb.visible_sheets().len();
        let hidden = !self.wb.hidden_sheets().is_empty();
        let item = |i: u32, zh: &'static str, en: &'static str, enabled: bool, run: fn(&mut Self, u32, &mut Window, &mut Context<Self>)| {
            crate::ui::menu_row(("tab-menu", i), group.clone()).when(!enabled, |e| e.opacity(0.4))
                .child(div().text_size(px(13.)).whitespace_nowrap().text_color(fluent::text()).child(tr(zh, en)))
                .on_click(cx.listener(move |v, _, w, cx| { v.tab_menu = None; if enabled && v.dlg.is_none() { run(v, sheet, w, cx); } cx.notify(); }))
                .into_any_element()
        };
        let rows = vec![
            item(0, "插入工作表", "Insert sheet", true, |v, _, _, cx| v.add_sheet(cx)),
            item(1, "删除工作表", "Delete sheet", visible > 1, |v, s, _, cx| { let _ = v.wb.model.set_selected_sheet(s); v.delete_sheet(cx) }),
            item(2, "重命名", "Rename", true, |v, s, w, cx| v.open_rename_sheet(s, w, cx)),
            item(3, "移动或复制…", "Move or copy…", true, |v, s, w, cx| v.open_move_sheet(s, w, cx)),
            item(4, "隐藏工作表", "Hide sheet", visible > 1, |v, s, _, cx| v.hide_sheet(s, cx)),
            item(5, "取消隐藏…", "Unhide…", hidden, |v, _, w, cx| v.open_unhide(w, cx)),
        ];
        let current = self.wb.tab_color(sheet);
        let swatches = div().px(px(13.)).pt(px(4.)).pb(px(6.)).flex().flex_col().gap(px(4.))
            .child(div().text_size(px(12.)).text_color(fluent::text_secondary()).child(tr("工作表标签颜色", "Tab color")))
            .child(div().flex().flex_wrap().gap(px(2.)).w(px(176.))
                .child(div().id("tab-color-none").h(px(20.)).px(px(6.)).flex().items_center().rounded(px(3.)).border_1().border_color(if current.is_none() { fluent::accent(Family::Sheet) } else { fluent::stroke() }).text_size(px(11.)).cursor_pointer().child(tr("无", "None"))
                    .on_click(cx.listener(move |v, _, _, cx| v.set_tab_color(sheet, None, cx))))
                .children(crate::fd::SWATCHES.iter().copied().enumerate().map(|(i, c)| crate::fd::swatch(("tab-color", i), c, current == Some(c), Family::Sheet).on_click(cx.listener(move |v, _, _, cx| v.set_tab_color(sheet, Some(c), cx))).into_any_element())));
        let panel = deferred(anchored().anchor(Corner::BottomLeft).position(at).snap_to_window_with_margin(px(8.)).child(
            div().id("tab-menu").occlude().bg(fluent::surface()).border_1().border_color(fluent::divider()).rounded(px(8.)).shadow_lg().py(px(4.)).w(px(200.))
                .children(rows).child(crate::fd::divider().my(px(4.))).child(swatches),
        )).with_priority(2);
        div().absolute().size(px(0.)).child(backdrop).child(panel).into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::{fit_columns,fit_rows,span,DEF_ROW_H};
    use pureoffice_sheet::{Workbook,calc::{self,types::Style}};

    fn chars(_: &Style, s: &str) -> f32 { s.chars().count() as f32 * 7. }

    #[test]
    fn autofit_measures_the_widest_text_and_wrapped_rows() {
        let mut wb = Workbook::new("fit");
        wb.model.set_user_input(0, 1, 1, "short").unwrap();
        wb.model.set_user_input(0, 2, 1, "a much longer value").unwrap();
        wb.model.set_user_input(0, 1, 2, "x").unwrap();
        wb.model.evaluate();
        let cols = fit_columns(&wb, 0, (1, 3), (1, 2), chars);
        assert_eq!(cols, vec![(1, (19. * 7. + 10f64).ceil()), (2, 17.)]);
        let area = calc::expressions::types::Area { sheet: 0, row: 2, column: 1, width: 1, height: 1 };
        wb.model.update_range_style(&area, "alignment.wrap_text", "true").unwrap();
        wb.model.set_columns_width(0, 1, 1, 70.).unwrap();
        let rows = fit_rows(&wb, 0, (1, 2), (1, 2), chars);
        assert_eq!(rows[0], (1, DEF_ROW_H));
        assert!(rows[1].1 > DEF_ROW_H * 1.5, "{rows:?}");
        assert_eq!(span(3, 1_048_576, 10, 1_048_576), (3, 10));
        assert_eq!(span(3, 5, 10, 1_048_576), (3, 5));
    }
}
