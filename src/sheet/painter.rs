//! 格式刷: one click picks the selection's formats for the next selection,
//! a double-click keeps painting until Esc or another click on the button.

use super::SheetView;
use gpui::*;

impl SheetView {
    /// The 格式刷 button: `sticky` from a double-click.
    pub fn format_painter(&mut self, sticky: bool, cx: &mut Context<Self>) {
        if self.refuse(super::protect_ui::Guard::Format, cx) { return; }
        self.commit(cx);
        if !sticky && self.x.brush.is_some() { self.x.brush = None; cx.notify(); return; }
        self.x.brush = Some((self.wb.pick_styles(), sticky));
        cx.notify();
    }

    pub fn brush_active(&self) -> bool { self.x.brush.is_some() }

    /// Esc: leave 格式刷 mode.
    pub(super) fn cancel_brush(&mut self, cx: &mut Context<Self>) -> bool {
        if self.x.brush.take().is_none() { return false }
        cx.notify();
        true
    }

    /// The grid's mouse-up: paint the selection just made.
    pub(super) fn apply_brush(&mut self, cx: &mut Context<Self>) {
        if self.refuse(super::protect_ui::Guard::Format, cx) { return; }
        let Some((styles, sticky)) = self.x.brush.take() else { return };
        match self.wb.brush(&styles) {
            Ok(()) => { self.history.note_navigation(&self.wb); self.changed(cx); }
            Err(e) => { self.note = Some(e.into()); cx.notify(); }
        }
        if sticky { self.x.brush = Some((styles, true)); }
    }
}

#[cfg(test)]
mod tests {
    use super::SheetView;
    use gpui::{Focusable as _, Entity, Modifiers, MouseButton, Pixels, Point, TestAppContext, VisualTestContext, point, px, size};
    use pureoffice_sheet::Workbook;

    pub(in crate::sheet) fn cell_point(cx: &mut VisualTestContext, row: i32, col: i32) -> Point<Pixels> {
        let grid = cx.debug_bounds("sheet-grid").expect("grid");
        grid.origin + point(px(90. * (col as f32 - 0.5)), px(25. * (row as f32 - 0.5)))
    }

    fn view(cx: &mut TestAppContext) -> (Entity<SheetView>, &mut VisualTestContext) {
        cx.update(crate::input::bind_keys); cx.update(super::super::bind_keys);
        let mut wb = Workbook::new("brush");
        wb.fill(0, &[vec!["a".into(), "b".into()], vec!["1".into(), "2".into()], vec!["3".into(), "4".into()]]).unwrap();
        let (view, cx) = cx.add_window_view(|window, cx| SheetView::build(wb, None, "brush".into(), window, cx));
        cx.simulate_resize(size(px(1000.), px(700.)));
        cx.update(|window, app| window.draw(app).clear());
        (view, cx)
    }

    #[gpui::test]
    fn single_click_paints_once_and_undoes(cx: &mut TestAppContext) {
        let (view, cx) = view(cx);
        cx.update(|window, app| view.update(app, |v, cx| { v.wb.select((1, 1), (1, 1)); v.set_style("font.b", "true", cx); window.focus(&v.field.focus_handle(cx)); v.format_painter(false, cx); }));
        assert!(view.update(cx, |v, _| v.brush_active()));
        cx.update(|window, app| window.draw(app).clear());
        let (from, to) = (cell_point(cx, 2, 1), cell_point(cx, 3, 2));
        cx.simulate_mouse_down(from, MouseButton::Left, Modifiers::default());
        cx.simulate_mouse_move(to, Some(MouseButton::Left), Modifiers::default());
        cx.simulate_mouse_up(to, MouseButton::Left, Modifiers::default());
        view.update(cx, |v, _| {
            assert!(!v.brush_active(), "one-shot brush turns off");
            assert!((2..=3).all(|r| (1..=2).all(|c| v.wb.model.get_cell_style(0, r, c).unwrap().font.b)));
            assert_eq!(v.wb.model.get_formatted_cell_value(0, 3, 2).unwrap(), "4");
        });
        view.update(cx, |v, cx| v.undo(cx));
        view.update(cx, |v, _| assert!(!v.wb.model.get_cell_style(0, 3, 2).unwrap().font.b));
    }

    #[gpui::test]
    fn double_click_keeps_painting_until_escape(cx: &mut TestAppContext) {
        let (view, cx) = view(cx);
        cx.update(|window, app| view.update(app, |v, cx| { v.wb.select((1, 1), (1, 1)); v.set_style("font.i", "true", cx); window.focus(&v.field.focus_handle(cx)); v.format_painter(false, cx); v.format_painter(true, cx); }));
        cx.update(|window, app| window.draw(app).clear());
        for row in [2, 3] { let p = cell_point(cx, row, 2); cx.simulate_click(p, Modifiers::default()); cx.update(|window, app| window.draw(app).clear()); }
        view.update(cx, |v, _| { assert!(v.brush_active()); assert!(v.wb.model.get_cell_style(0, 2, 2).unwrap().font.i && v.wb.model.get_cell_style(0, 3, 2).unwrap().font.i); });
        cx.simulate_keystrokes("escape");
        view.update(cx, |v, _| assert!(!v.brush_active()));
        let p = cell_point(cx, 3, 1); cx.simulate_click(p, Modifiers::default());
        view.update(cx, |v, _| assert!(!v.wb.model.get_cell_style(0, 3, 1).unwrap().font.i));
        // A single click on the button while sticky turns it off too.
        view.update(cx, |v, cx| { v.format_painter(true, cx); v.format_painter(false, cx); assert!(!v.brush_active()); });
    }
}
