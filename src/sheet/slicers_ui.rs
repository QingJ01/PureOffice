//! 切片器 panels over the grid: pick values to filter a table, drag the
//! header to move, the 切片器 tab to delete; the 插入切片器 dialog.

use super::*;
use super::ext::XDialog;
use super::protect_ui::Guard;
use pureoffice_sheet::ChartRect;
use std::collections::BTreeSet;

pub struct SlicerDialog { table: usize, cols: BTreeSet<usize> }
pub struct SlicerDrag { index: usize, start: (f64, f64), rect: ChartRect }

impl SheetView {
    /// 插入切片器: for the table under the cursor, one panel per checked column.
    pub fn open_slicer(&mut self, cx: &mut Context<Self>) {
        if self.dlg.is_some() || self.refuse(Guard::Objects, cx) { return }
        if !self.settle(cx) { return }
        let Some(table) = self.current_table() else {
            self.note = Some(crate::settings::tr("请将光标放在表格中，再插入切片器。", "Put the cursor in a table to insert a slicer.").into());
            return cx.notify();
        };
        self.dlg = Some(Dlg::X(XDialog::Slicer(SlicerDialog { table, cols: BTreeSet::new() })));
        cx.notify();
    }

    pub(super) fn slicer_dialog(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let Some(Dlg::X(XDialog::Slicer(d))) = &self.dlg else { return div().into_any_element() };
        let tr = crate::settings::tr;
        let cols: Vec<String> = self.wb.x.tables.get(d.table).map(|t| t.columns.iter().map(|c| c.name.clone()).collect()).unwrap_or_default();
        div().flex().flex_col().gap(px(6.))
            .child(crate::fd::hint(tr("选择要为其创建切片器的列。", "Pick the columns to make slicers for.")))
            .children(cols.into_iter().enumerate().map(|(i, name)| crate::fd::checkbox(("slicer-col", i), name, d.cols.contains(&i), Family::Sheet).debug_selector(move || format!("slicer-col-{i}"))
                .on_click(cx.listener(move |v, _, _, cx| { if let Some(Dlg::X(XDialog::Slicer(d))) = &mut v.dlg && !d.cols.remove(&i) { d.cols.insert(i); } cx.notify(); })).into_any_element()))
            .into_any_element()
    }

    pub(super) fn apply_slicer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Dlg::X(XDialog::Slicer(d))) = &self.dlg else { return };
        let (table, cols) = (d.table, d.cols.clone());
        let names: Vec<String> = cols.iter().filter_map(|&i| self.wb.x.tables.get(table)?.columns.get(i).map(|c| c.name.clone())).collect();
        self.close_dlg(window, cx);
        let sheet = self.sheet();
        let mut last = None;
        for (n, name) in names.iter().enumerate() {
            match self.wb.add_slicer(sheet, table, name, n) { Ok(i) => last = Some(i), Err(e) => self.note = Some(e.into()) }
        }
        if last.is_some() { self.x.slicer = last; self.x.drawing = None; self.changed(cx); }
    }

    /// The selected slicer (its tab shows).
    pub fn slicer_selected(&self) -> bool { self.picked_slicer().is_some() }

    /// Its index, when it is on the sheet that shows.
    pub(super) fn picked_slicer(&self) -> Option<usize> {
        let i = self.x.slicer?;
        (self.wb.x.slicers.get(i)?.sheet == self.wb.sheet_name(self.sheet())?).then_some(i)
    }

    pub fn delete_slicer(&mut self, cx: &mut Context<Self>) {
        let Some(i) = self.picked_slicer() else { return };
        self.x.slicer = None;
        if self.refuse(Guard::Objects, cx) { return }
        if self.wb.remove_slicer(i) { self.changed(cx) }
    }

    /// Clicking a value: it alone (⌘ / ⇧ toggles it among the others); `None` clears.
    pub fn slicer_pick(&mut self, i: usize, value: Option<String>, add: bool, cx: &mut Context<Self>) {
        if self.refuse(Guard::Filter, cx) || !self.settle(cx) { return }
        self.x.slicer = Some(i);
        self.x.drawing = None;
        match self.wb.slicer_pick(i, value.as_deref(), add) {
            Ok(()) => self.changed(cx),
            Err(e) => { self.note = Some(e.into()); cx.notify(); }
        }
    }

    fn begin_slicer_drag(&mut self, i: usize, position: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        self.x.slicer = Some(i);
        self.x.drawing = None;
        window.focus(&self.field.focus_handle(cx));
        if !self.wb.sheet_allows(self.sheet(), "objects") { return cx.notify() }
        let Some(rect) = self.wb.slicer_rect(i) else { return };
        self.x.slicer_drag = Some(SlicerDrag { index: i, start: self.chart_world_point(position), rect });
        cx.notify();
    }

    pub(super) fn move_slicer_drag(&mut self, ev: &MouseMoveEvent, cx: &mut Context<Self>) -> bool {
        let Some(d) = &self.x.slicer_drag else { return false };
        if ev.pressed_button != Some(MouseButton::Left) { return self.finish_slicer_drag(cx) }
        let p = self.chart_world_point(ev.position);
        let r = ChartRect { x: (d.rect.x + p.0 - d.start.0).max(0.), y: (d.rect.y + p.1 - d.start.1).max(0.), ..d.rect };
        let i = d.index;
        if self.wb.set_slicer_rect(i, r) { cx.notify(); }
        true
    }

    pub(super) fn finish_slicer_drag(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(d) = self.x.slicer_drag.take() else { return false };
        if self.wb.slicer_rect(d.index).is_some_and(|r| (r.x, r.y) != (d.rect.x, d.rect.y)) { self.changed(cx) } else { cx.notify() }
        true
    }

    /// The slicer panels of the sheet, placed like the floating drawings.
    pub(super) fn floating_slicers(&mut self, cols: &[(i32, f32, f32)], rows: &[(i32, f32, f32)], width: f32, height: f32, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let sheet = self.sheet();
        let list: Vec<(usize, String, ChartRect)> = self.wb.slicers_on(sheet).into_iter().filter_map(|(i, s)| Some((i, s.caption.clone(), self.wb.slicer_rect(i)?))).collect();
        if list.is_empty() { return vec![] }
        let z = self.zoom;
        let q = self.pane_quads(cols, rows, width, height);
        let (fw, fh) = (q[0].2, q[0].3);
        let ((tx, ty), (fx, fy), (sx, sy)) = self.pane_origins();
        let accent = fluent::accent(Family::Sheet);
        let mut out = vec![];
        for (i, caption, r) in list {
            // Panels sit in the scrolling pane unless they start in the frozen part.
            let (x, y) = (if r.x >= tx && r.x < fx { (r.x - tx) as f32 * z } else { fw + (r.x - sx) as f32 * z }, if r.y >= ty && r.y < fy { (r.y - ty) as f32 * z } else { fh + (r.y - sy) as f32 * z });
            let (w, h) = (r.width as f32 * z, r.height as f32 * z);
            if x + w < 0. || y + h < 0. || x > width || y > height { continue }
            let items = self.wb.slicer_items(i).map(|x| x.2).unwrap_or_default();
            let filtered = items.iter().any(|x| !x.1);
            let selected = self.x.slicer == Some(i);
            let buttons: Vec<AnyElement> = items.into_iter().enumerate().map(|(k, (value, on))| {
                let v2 = value.clone();
                div().id(("slicer-item", i * 4096 + k)).debug_selector(move || format!("slicer-{i}-item-{k}")).h(px(22. * z)).px(px(6. * z)).flex().items_center().rounded(px(3.)).text_size(px(11. * z)).overflow_hidden()
                    .when(on, |d| d.bg(accent.opacity(0.18)).text_color(fluent::text()))
                    .when(!on, |d| d.bg(fluent::hover()).text_color(fluent::text_disabled()))
                    .cursor_pointer()
                    .child(if value.is_empty() { crate::settings::tr("(空白)", "(blank)").to_string() } else { value })
                    .on_mouse_down(MouseButton::Left, cx.listener(move |v, ev: &MouseDownEvent, _, cx| { cx.stop_propagation(); v.slicer_pick(i, Some(v2.clone()), ev.modifiers.platform || ev.modifiers.shift || ev.modifiers.control, cx) }))
                    .into_any_element()
            }).collect();
            out.push(div().id(("slicer", i)).debug_selector(move || format!("slicer-{i}")).absolute().left(px(x)).top(px(y)).w(px(w)).h(px(h)).occlude()
                .bg(fluent::surface()).border_1().border_color(if selected { accent } else { fluent::stroke() }).rounded(px(4.)).shadow(crate::theme::shadow_card()).flex().flex_col().overflow_hidden()
                .on_scroll_wheel(cx.listener(|v, ev, _, cx| { v.scroll_grid(ev, cx); cx.stop_propagation(); }))
                .child(div().id(("slicer-head", i)).debug_selector(move || format!("slicer-{i}-head")).h(px(26. * z)).px(px(8. * z)).flex().items_center().gap(px(4.)).cursor_move().border_b_1().border_color(fluent::divider())
                    .child(div().flex_1().min_w_0().overflow_hidden().text_size(px(12. * z)).font_weight(FontWeight::SEMIBOLD).child(caption))
                    .child(div().id(("slicer-clear", i)).debug_selector(move || format!("slicer-{i}-clear")).size(px(18. * z)).flex().items_center().justify_center().rounded(px(3.)).cursor_pointer().hover(|d| d.bg(fluent::hover()))
                        .child(fluent::icon("dismiss", 12. * z, if filtered { accent } else { fluent::text_disabled() }))
                        .on_mouse_down(MouseButton::Left, cx.listener(move |v, _, _, cx| { cx.stop_propagation(); v.slicer_pick(i, None, false, cx) })))
                    .on_mouse_down(MouseButton::Left, cx.listener(move |v, ev: &MouseDownEvent, window, cx| { cx.stop_propagation(); v.begin_slicer_drag(i, ev.position, window, cx) })))
                .child(div().id(("slicer-items", i)).flex_1().overflow_y_scroll().p(px(6. * z)).flex().flex_col().gap(px(4. * z)).children(buttons))
                .into_any_element());
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::super::SheetView;
    use gpui::Modifiers;
    use pureoffice_sheet::{DvErrorStyle, DvKind, DvOperator};

    #[gpui::test]
    fn insert_slicer_pick_values_move_and_delete(cx: &mut gpui::TestAppContext) {
        cx.update(crate::input::bind_keys);
        cx.update(super::super::bind_keys);
        let mut wb = pureoffice_sheet::Workbook::new("Slicer");
        for (r, row) in [["地区", "金额"], ["东", "10"], ["西", "20"], ["东", "30"]].iter().enumerate() { for (c, v) in row.iter().enumerate() { wb.model.set_user_input(0, r as i32 + 1, c as i32 + 1, v).unwrap(); } }
        wb.model.evaluate();
        wb.create_table(0, (1, 1, 4, 2), true, "TableStyleMedium2", "表", "列").unwrap();
        let (view, cx) = cx.add_window_view(|window, cx| SheetView::build(wb, None, "Slicer".into(), window, cx));
        cx.simulate_resize(gpui::size(gpui::px(1200.), gpui::px(800.)));
        view.update(cx, |v, cx| { v.wb.select((2, 1), (2, 1)); v.open_slicer(cx); });
        cx.update(|window, app| window.draw(app).clear());
        let b = cx.debug_bounds("slicer-col-0").unwrap();
        cx.simulate_click(b.center(), Modifiers::default());
        cx.update(|window, app| window.draw(app).clear());
        let b = cx.debug_bounds("sheet-dialog-confirm").unwrap();
        cx.simulate_click(b.center(), Modifiers::default());
        cx.update(|window, app| window.draw(app).clear());
        view.update(cx, |v, _| { assert!(v.dlg.is_none()); assert_eq!(v.wb.x.slicers.len(), 1); assert!(v.slicer_selected()); });
        // 西 is the second button (东, 西 sorted).
        let b = cx.debug_bounds("slicer-0-item-1").expect("slicer buttons on screen");
        cx.simulate_click(b.center(), Modifiers::default());
        view.update(cx, |v, _| assert_eq!((2..=4).map(|r| v.wb.model.get_model().is_row_hidden(0, r).unwrap()).collect::<Vec<_>>(), [true, false, true]));
        cx.update(|window, app| window.draw(app).clear());
        let b = cx.debug_bounds("slicer-0-clear").unwrap();
        cx.simulate_click(b.center(), Modifiers::default());
        view.update(cx, |v, cx| {
            assert!((2..=4).all(|r| !v.wb.model.get_model().is_row_hidden(0, r).unwrap()));
            v.undo(cx);
            assert!(v.wb.model.get_model().is_row_hidden(0, 2).unwrap());
        });
        // Drag the header.
        cx.update(|window, app| window.draw(app).clear());
        let head = cx.debug_bounds("slicer-0-head").unwrap();
        let x0 = view.update(cx, |v, _| v.wb.slicer_rect(0).unwrap().x);
        cx.simulate_mouse_down(head.center(), gpui::MouseButton::Left, Modifiers::default());
        cx.simulate_mouse_move(head.center() + gpui::point(gpui::px(60.), gpui::px(0.)), gpui::MouseButton::Left, Modifiers::default());
        cx.simulate_mouse_up(head.center() + gpui::point(gpui::px(60.), gpui::px(0.)), gpui::MouseButton::Left, Modifiers::default());
        view.update(cx, |v, cx| {
            assert!((v.wb.slicer_rect(0).unwrap().x - x0 - 60. / v.zoom as f64).abs() < 2.);
            v.delete_slicer(cx);
            assert!(v.wb.x.slicers.is_empty());
            v.undo(cx);
            assert_eq!(v.wb.x.slicers.len(), 1);
        });
        // Delete takes the picked slicer, not the cells; on another sheet it leaves it alone.
        for (sheet, left) in [(1, 1), (0, 0)] {
            cx.update(|window, app| view.update(app, |v, cx| {
                if sheet == 1 { v.add_sheet(cx); v.show_sheet(0); v.x.slicer = Some(0); v.show_sheet(1); assert!(!v.slicer_selected()); } else { v.show_sheet(0); v.x.slicer = Some(0); assert!(v.slicer_selected()); }
                window.focus(&gpui::Focusable::focus_handle(&v.field, cx));
            }));
            cx.update(|window, app| window.draw(app).clear());
            cx.simulate_keystrokes("delete");
            view.update(cx, |v, _| { assert_eq!(v.wb.x.slicers.len(), left); assert_eq!(v.wb.model.get_cell_content(0, 2, 1).unwrap(), "东"); });
        }
    }

    /// What is being typed goes into the cell it was typed in, not into the
    /// one the cursor lands on when a command hides or moves that row.
    #[gpui::test]
    fn typing_ends_before_rows_are_hidden_or_moved(cx: &mut gpui::TestAppContext) {
        cx.update(crate::input::bind_keys);
        cx.update(super::super::bind_keys);
        let mut wb = pureoffice_sheet::Workbook::new("Pending");
        for (r, row) in [["Area", "Sum"], ["East", "10"], ["West", "20"]].iter().enumerate() { for (c, v) in row.iter().enumerate() { wb.model.set_user_input(0, r as i32 + 1, c as i32 + 1, v).unwrap(); } }
        wb.create_table(0, (1, 1, 3, 2), true, "TableStyleMedium2", "Table", "Column").unwrap();
        wb.add_slicer(0, 0, "Area", 0).unwrap();
        wb.group(0, true, 2, 2).unwrap();
        let (view, cx) = cx.add_window_view(|window, cx| SheetView::build(wb, None, "Pending".into(), window, cx));
        cx.simulate_resize(gpui::size(gpui::px(1200.), gpui::px(800.)));
        let click = |cx: &mut gpui::VisualTestContext, selector: &'static str| {
            cx.update(|window, app| window.draw(app).clear());
            let b = cx.debug_bounds(selector).unwrap_or_else(|| panic!("{selector} is not on screen"));
            cx.simulate_click(b.center(), Modifiers::default());
        };
        let start = |cx: &mut gpui::VisualTestContext, text: &str| {
            cx.update(|window, app| view.update(app, |v, cx| { v.select((2, 2), (2, 2), cx); v.begin_edit(window, cx); v.field.update(cx, |f, cx| f.set_text(text, cx)); }));
        };
        let cells = |v: &SheetView, rows: std::ops::RangeInclusive<i32>| rows.map(|r| [1, 2].map(|c| v.wb.model.get_cell_content(0, r, c).unwrap())).collect::<Vec<_>>();
        let row = |a: &str, b: &str| [a.to_string(), b.to_string()];
        let hidden = |v: &SheetView, r: i32| v.wb.model.get_model().is_row_hidden(0, r).unwrap();
        // West in the slicer hides row 2; Enter then only moves on.
        start(cx, "99");
        click(cx, "slicer-0-item-1");
        view.update(cx, |v, _| assert!(hidden(v, 2)));
        cx.simulate_keystrokes("enter");
        view.update(cx, |v, cx| {
            assert_eq!(cells(v, 2..=3), [row("East", "99"), row("West", "20")]);
            v.undo(cx);
            assert!(!hidden(v, 2) && cells(v, 2..=2) == [row("East", "99")], "the filter and the typing are an undo step each");
        });
        // A group's button, 隐藏行, and rows put in above.
        start(cx, "98");
        click(cx, "outline-row-toggle-1-2");
        cx.simulate_keystrokes("enter");
        view.update(cx, |v, cx| { assert_eq!(cells(v, 2..=3), [row("East", "98"), row("West", "20")]);v.outline_level(true, 2, cx); });
        start(cx, "97");
        view.update(cx, |v, cx| v.hide(true, true, cx));
        cx.simulate_keystrokes("enter");
        view.update(cx, |v, cx| { assert_eq!(cells(v, 2..=3), [row("East", "97"), row("West", "20")]);v.undo(cx); });
        start(cx, "96");
        view.update(cx, |v, cx| v.insert_rows(cx));
        cx.simulate_keystrokes("enter");
        view.update(cx, |v, _| assert_eq!(cells(v, 2..=4), [row("", ""), row("East", "96"), row("West", "20")]));
        // 数据验证 asks about the value first: nothing is filtered meanwhile.
        view.update(cx, |v, _| {
            let rule = pureoffice_sheet::DataValidation { sqref: "B2:B9".into(), kind: DvKind::Whole, operator: DvOperator::LessThan, formula1: Some("50".into()), error_style: DvErrorStyle::Warning, show_error: true, ..Default::default() };
            v.wb.dv_add(0, rule).unwrap();
        });
        start(cx, "77");
        click(cx, "slicer-0-item-1");
        view.update(cx, |v, _| assert!(matches!(v.dlg, Some(super::super::Dlg::ValidationAlert(_))) && (2..=4).all(|r| !hidden(v, r))));
    }
}
