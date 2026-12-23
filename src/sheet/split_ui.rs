//! 拆分窗口: splitting at the active cell and the pane geometry the grid,
//! floating objects and scrolling share with 冻结窗格. Split panes ride on
//! the frozen counts; the top / left pane then starts at the split's own
//! first row / column and the main pane may scroll back to row 1.

use super::*;
use pureoffice_sheet::panes::Split;

/// Pane sizes (`fr` rows above, `fc` columns left), where the top / left
/// pane starts, and whether it is a split rather than frozen.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Panes { pub fr: i32, pub fc: i32, pub top: i32, pub left: i32, pub split: bool }

impl Panes {
    /// The first row / column the main pane can scroll to.
    pub fn min_row(&self) -> i32 { if self.split { 1 } else { self.fr + 1 } }
    pub fn min_col(&self) -> i32 { if self.split { 1 } else { self.fc + 1 } }
}

/// How many entries at the start of a laid-out row / column list belong to
/// the top / left pane (they climb from `first`; the main pane breaks that).
pub fn pane_len(v: &[(i32, f32, f32)], first: i32, n: i32) -> usize {
    let mut k = 0;
    while k < v.len() && v[k].0 >= first && v[k].0 < first + n && (k == 0 || v[k].0 > v[k - 1].0) { k += 1; }
    k
}

impl SheetView {
    pub fn panes(&self) -> Panes {
        let s = self.sheet();
        let (fr, fc) = (self.wb.model.get_frozen_rows_count(s).unwrap_or(0), self.wb.model.get_frozen_columns_count(s).unwrap_or(0));
        match self.wb.split(s) { Some(p) => Panes { fr, fc, top: p.top, left: p.left, split: true }, None => Panes { fr, fc, top: 1, left: 1, split: false } }
    }

    /// World points (unzoomed sheet pixels): the top-left pane's first cell,
    /// the cell just past it, and the main pane's first cell.
    pub(super) fn pane_origins(&self) -> ((f64, f64), (f64, f64), (f64, f64)) {
        let (s, p, view) = (self.sheet(), self.panes(), self.wb.model.get_selected_view());
        let o = |r: i32, c: i32| self.wb.cell_origin(s, r.clamp(1, 1_048_576), c.clamp(1, 16_384)).unwrap_or_default();
        (o(p.top, p.left), o(p.top + p.fr, p.left + p.fc), o(view.top_row.max(p.min_row()), view.left_column.max(p.min_col())))
    }

    /// The four clip panes of the grid: (left, top, width, height, world x, world y).
    pub(super) fn pane_quads(&self, cols: &[(i32, f32, f32)], rows: &[(i32, f32, f32)], width: f32, height: f32) -> [(f32, f32, f32, f32, f64, f64); 4] {
        let p = self.panes();
        let fw = cols[..pane_len(cols, p.left, p.fc)].iter().map(|c| c.2).sum::<f32>().min(width);
        let fh = rows[..pane_len(rows, p.top, p.fr)].iter().map(|r| r.2).sum::<f32>().min(height);
        let ((tx, ty), _, (sx, sy)) = self.pane_origins();
        [(0., 0., fw, fh, tx, ty), (fw, 0., width - fw, fh, sx, ty), (0., fh, fw, height - fh, tx, sy), (fw, fh, width - fw, height - fh, sx, sy)]
    }

    pub fn split_on(&self) -> bool { self.wb.split(self.sheet()).is_some() }

    /// 拆分 at the active cell (the middle of the window from A1-ish cells),
    /// or 取消拆分; either replaces frozen panes. The view does not jump.
    pub fn toggle_split(&mut self, cx: &mut Context<Self>) {
        self.commit(cx);
        let s = self.sheet();
        let view = self.wb.model.get_selected_view();
        let p = self.panes();
        if let Some(old) = self.wb.split(s) {
            if self.wb.set_split(s, None).is_ok() { let _ = self.wb.model.set_top_left_visible_cell(old.top, old.left); }
            return self.changed(cx);
        }
        let (top, left) = (view.top_row.max(p.min_row()), view.left_column.max(p.min_col()));
        let (r, c) = self.cursor();
        let (mut rows, mut cols) = ((r - top).max(0), (c - left).max(0));
        if rows == 0 && cols == 0 { let (vr, vc) = self.visible_counts(); rows = (vr / 2).max(1); cols = (vc / 2).max(1); }
        if self.wb.set_split(s, Some(Split { top, left, rows, cols })).is_ok() {
            let _ = self.wb.model.set_top_left_visible_cell((top + rows).min(1_048_576), (left + cols).min(16_384));
        }
        self.wheel = (0., 0.);
        self.changed(cx);
    }

    /// The wheel over the top / left pane scrolls the split pane; returns the
    /// (rows, columns) left for the main pane.
    pub(super) fn scroll_split_pane(&mut self, position: Point<Pixels>, dr: i32, dc: i32) -> (i32, i32) {
        let p = self.panes();
        if !p.split { return (dr, dc) }
        let ((tx, ty), (fx, fy), _) = self.pane_origins();
        let at = position - self.grid_origin.get();
        let (x, y) = (f32::from(at.x) / self.zoom, f32::from(at.y) / self.zoom);
        let (in_top, in_left) = (p.fr > 0 && (y as f64) < fy - ty, p.fc > 0 && (x as f64) < fx - tx);
        let s = self.sheet();
        self.wb.scroll_split(s, if in_top { dr } else { 0 }, if in_left { dc } else { 0 });
        (if in_top { 0 } else { dr }, if in_left { 0 } else { dc })
    }

    /// The split bars over the grid.
    pub(super) fn split_bars(&self, cols: &[(i32, f32, f32)], rows: &[(i32, f32, f32)], width: f32, height: f32) -> Vec<AnyElement> {
        let p = self.panes();
        if !p.split { return vec![] }
        let q = self.pane_quads(cols, rows, width, height);
        let (fw, fh) = (q[0].2, q[0].3);
        let bar = || div().absolute().bg(fluent::text_disabled());
        let mut out = vec![];
        if p.fr > 0 { out.push(bar().debug_selector(|| "sheet-split-h".into()).left_0().w(px(width)).top(px(fh - 1.)).h(px(3.)).into_any_element()); }
        if p.fc > 0 { out.push(bar().debug_selector(|| "sheet-split-v".into()).top_0().h(px(height)).left(px(fw - 1.)).w(px(3.)).into_any_element()); }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::super::SheetView;
    use gpui::{Modifiers, ScrollDelta, ScrollWheelEvent, TestAppContext, point, px, size};

    #[gpui::test]
    fn split_at_cursor_scrolls_panes_apart_and_undoes(cx: &mut TestAppContext) {
        cx.update(crate::input::bind_keys); cx.update(super::super::bind_keys);
        let mut wb = pureoffice_sheet::Workbook::new("split");
        for r in 1..=60 { wb.model.set_user_input(0, r, 1, &format!("row {r}")).unwrap(); }
        let (view, cx) = cx.add_window_view(|window, cx| SheetView::build(wb, None, "split".into(), window, cx));
        cx.simulate_resize(size(px(1200.), px(800.)));
        cx.update(|window, app| window.draw(app).clear());
        view.update(cx, |v, cx| { v.wb.select((5, 3), (5, 3)); v.toggle_split(cx); });
        view.update(cx, |v, _| {
            let p = v.panes();
            assert!(p.split && (p.fr, p.fc, p.top, p.left) == (4, 2, 1, 1), "{p:?}");
            assert_eq!(v.wb.model.get_selected_view().top_row, 5);
        });
        cx.update(|window, app| window.draw(app).clear());
        assert!(cx.debug_bounds("sheet-split-h").is_some() && cx.debug_bounds("sheet-split-v").is_some());
        // The wheel over the bottom pane scrolls it alone, back up to row 1 even.
        let grid = cx.debug_bounds("sheet-grid").unwrap();
        let wheel = |cx: &mut gpui::VisualTestContext, at: gpui::Point<gpui::Pixels>, dy: f32| cx.simulate_event(ScrollWheelEvent { position: at, delta: ScrollDelta::Pixels(point(px(0.), px(dy))), modifiers: Modifiers::default(), ..Default::default() });
        wheel(cx, grid.bottom_right() - point(px(50.), px(50.)), -400.);
        view.update(cx, |v, _| { assert!(v.wb.model.get_selected_view().top_row > 5); assert_eq!(v.wb.split(0).unwrap().top, 1); });
        wheel(cx, grid.bottom_right() - point(px(50.), px(50.)), 4000.);
        view.update(cx, |v, _| assert_eq!(v.wb.model.get_selected_view().top_row, 1));
        // Over the top pane: only the split pane moves.
        wheel(cx, grid.origin + point(px(300.), px(10.)), -100.);
        view.update(cx, |v, cx| {
            assert!(v.wb.split(0).unwrap().top > 1);
            assert_eq!(v.wb.model.get_selected_view().top_row, 1);
            // Freezing replaces the split; undo brings it back.
            v.freeze(1, 0, cx);
            assert!(!v.split_on() && v.panes().fr == 1);
            v.undo(cx);
            assert!(v.split_on());
            v.toggle_split(cx);
            assert!(!v.split_on() && v.panes().fr == 0 && v.panes().fc == 0);
        });
    }
}
