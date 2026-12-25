//! 分页预览: page boundaries over the grid (manual breaks solid, automatic
//! ones dashed), 「第 N 页」 under each page, gray outside what prints.
//! Dragging a boundary moves it and makes it a manual break.

use super::*;
use pureoffice_sheet::pagebreak::ViewMode;

pub struct BreakDrag { rows: bool, from: i32, to: i32 }

/// Screen span of rows / columns `lo..=hi` in a laid-out list (its last
/// climbing run: a split pane repeats rows).
pub fn screen_span(lo: i32, hi: i32, v: &[(i32, f32, f32)]) -> Option<(f32, f32)> {
    let mut run: Option<(usize, usize)> = None;
    for (i, e) in v.iter().enumerate().filter(|(_, e)| e.0 >= lo && e.0 <= hi) {
        run = match run { Some((a, b)) if b + 1 == i && v[b].0 < e.0 => Some((a, i)), _ => Some((i, i)) };
    }
    let (a, b) = run?;
    Some((v[a].1, v[b].1 + v[b].2))
}

/// Where row / column `at` starts on screen, or the near edge when it is
/// scrolled off (before → 0, after → `end`).
fn edge(at: i32, v: &[(i32, f32, f32)], end: f32) -> f32 {
    if let Some(e) = v.iter().rev().find(|e| e.0 == at) { return e.1 }
    if v.last().is_some_and(|e| at > e.0) { end } else if let Some(e) = v.iter().rev().find(|e| e.0 > at) { e.1 } else { 0. }
}

impl SheetView {
    pub fn page_break_preview(&self) -> bool { self.wb.view_mode(self.sheet()) == ViewMode::PageBreakPreview }

    /// 普通 / 分页预览.
    pub fn set_view_mode(&mut self, mode: ViewMode, cx: &mut Context<Self>) {
        let s = self.sheet();
        if self.wb.view_mode(s) == mode { return }
        self.commit(cx);
        self.wb.set_view_mode(s, mode);
        self.changed(cx);
    }

    fn begin_break_drag(&mut self, rows: bool, at: i32, window: &mut Window, cx: &mut Context<Self>) {
        if self.refuse(super::protect_ui::Guard::Format, cx) { return }
        self.commit(cx);
        self.x.break_drag = Some(BreakDrag { rows, from: at, to: at });
        window.focus(&self.field.focus_handle(cx));
        cx.notify();
    }

    pub(super) fn move_break_drag(&mut self, ev: &MouseMoveEvent, cx: &mut Context<Self>) -> bool {
        if self.x.break_drag.is_none() { return false }
        if ev.pressed_button != Some(MouseButton::Left) { return self.finish_break_drag(cx) }
        let p = ev.position - self.grid_origin.get();
        let Some(d) = &mut self.x.break_drag else { return false };
        let (pos, list) = if d.rows { (f32::from(p.y), &self.x.laid.0) } else { (f32::from(p.x), &self.x.laid.1) };
        // The nearest edge between two rows / columns.
        if let Some(e) = list.iter().rev().find(|e| pos >= e.1 && pos < e.1 + e.2) { d.to = if pos > e.1 + e.2 / 2. { e.0 + 1 } else { e.0 }.max(2); }
        cx.notify();
        true
    }

    pub(super) fn finish_break_drag(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(d) = self.x.break_drag.take() else { return false };
        if d.to != d.from { let s = self.sheet(); self.wb.move_page_break(s, d.rows, d.from, d.to); self.changed(cx) } else { cx.notify() }
        true
    }

    /// The 分页预览 layer: gray outside the pages, boundaries, page numbers.
    pub(super) fn page_overlay(&mut self, cols: &[(i32, f32, f32)], rows: &[(i32, f32, f32)], width: f32, height: f32, reach: i32, cx: &mut Context<Self>) -> Vec<AnyElement> {
        if !self.page_break_preview() { return vec![] }
        let preview = self.wb.page_preview_to(self.sheet(), reach);
        let z = self.zoom;
        let Some(r1) = preview.pages.iter().map(|p| p.rows.0).min() else {
            return vec![div().absolute().inset_0().bg(fluent::text().opacity(0.08)).into_any_element()];
        };
        let r2 = preview.pages.iter().map(|p| p.rows.1).max().unwrap_or(r1);
        let c1 = preview.pages.iter().map(|p| p.cols.0).min().unwrap_or(1);
        let c2 = preview.pages.iter().map(|p| p.cols.1).max().unwrap_or(c1);
        let (x0, x1) = (edge(c1, cols, width), edge(c2 + 1, cols, width));
        let (y0, y1) = (edge(r1, rows, height), edge(r2 + 1, rows, height));
        let accent = fluent::accent(Family::Sheet);
        let mut out = vec![];
        // Gray around the printed block.
        let shade = fluent::text().opacity(0.08);
        for (l, t, w, h) in [(0., 0., width, y0), (0., y1, width, height - y1), (0., y0, x0, y1 - y0), (x1, y0, width - x1, y1 - y0)] {
            if w > 0. && h > 0. { out.push(div().absolute().left(px(l)).top(px(t)).w(px(w)).h(px(h)).bg(shade).into_any_element()); }
        }
        // 第 N 页.
        for (i, p) in preview.pages.iter().enumerate() {
            let (Some((py0, py1)), Some((px0, px1))) = (screen_span(p.rows.0, p.rows.1, rows), screen_span(p.cols.0, p.cols.1, cols)) else { continue };
            out.push(div().absolute().left(px(px0)).top(px(py0)).w(px(px1 - px0)).h(px(py1 - py0)).flex().items_center().justify_center().overflow_hidden()
                .debug_selector(move || format!("page-number-{}", i + 1))
                .text_size(px(36. * z)).font_weight(FontWeight::BOLD).text_color(fluent::text().opacity(0.16))
                .child(if crate::settings::english() { format!("Page {}", i + 1) } else { format!("第 {} 页", i + 1) }).into_any_element());
        }
        // Boundaries: the outline, then each break (the dragged one where it is going).
        let drag = self.x.break_drag.as_ref().map(|d| (d.rows, d.from, d.to));
        let mut lines: Vec<(f32, f32, f32, f32, bool)> = vec![(x0, y0, x1, y0, true), (x0, y1, x1, y1, true), (x0, y0, x0, y1, true), (x1, y0, x1, y1, true)];
        for (horizontal, list) in [(true, &preview.rows), (false, &preview.cols)] {
            for &(at, manual) in list {
                let (at, manual) = match drag { Some((h, from, to)) if h == horizontal && from == at => (to, true), _ => (at, manual) };
                if horizontal {
                    let y = edge(at, rows, height);
                    if y > 0. && y < height { lines.push((x0, y, x1, y, manual)); }
                    out.push(div().id(("page-break-row", at as usize)).debug_selector(move || format!("page-break-row-{at}")).absolute().left(px(x0)).top(px(y - 3.)).w(px((x1 - x0).max(0.))).h(px(6.)).cursor(CursorStyle::ResizeRow)
                        .on_mouse_down(MouseButton::Left, cx.listener(move |v, _, window, cx| { cx.stop_propagation(); v.begin_break_drag(true, at, window, cx) })).into_any_element());
                } else {
                    let x = edge(at, cols, width);
                    if x > 0. && x < width { lines.push((x, y0, x, y1, manual)); }
                    out.push(div().id(("page-break-col", at as usize)).debug_selector(move || format!("page-break-col-{at}")).absolute().top(px(y0)).left(px(x - 3.)).h(px((y1 - y0).max(0.))).w(px(6.)).cursor(CursorStyle::ResizeColumn)
                        .on_mouse_down(MouseButton::Left, cx.listener(move |v, _, window, cx| { cx.stop_propagation(); v.begin_break_drag(false, at, window, cx) })).into_any_element());
                }
            }
        }
        // A drag past the last automatic break still shows where it lands.
        if let Some((h, from, to)) = drag && !(if h { &preview.rows } else { &preview.cols }).iter().any(|b| b.0 == from) {
            if h { let y = edge(to, rows, height); lines.push((x0, y, x1, y, true)); } else { let x = edge(to, cols, width); lines.push((x, y0, x, y1, true)); }
        }
        out.insert(0, canvas(|_, _, _| {}, move |b, _, window, _| {
            for &(ax, ay, bx, by, solid) in &lines {
                let mut p = PathBuilder::stroke(px(2.));
                if !solid { p = p.dash_array(&[px(6.), px(4.)]); }
                p.move_to(b.origin + point(px(ax), px(ay))); p.line_to(b.origin + point(px(bx), px(by)));
                if let Ok(p) = p.build() { window.paint_path(p, accent); }
            }
        }).absolute().top_0().left_0().size_full().into_any_element());
        out
    }
}

#[cfg(test)]
mod tests {
    use super::super::SheetView;
    use gpui::{Modifiers, MouseButton, TestAppContext, point, px, size};
    use pureoffice_sheet::pagebreak::ViewMode;

    #[gpui::test]
    fn page_break_preview_numbers_pages_and_drags_breaks(cx: &mut TestAppContext) {
        cx.update(crate::input::bind_keys); cx.update(super::super::bind_keys);
        let mut wb = pureoffice_sheet::Workbook::new("pages");
        for r in 1..=120 { wb.model.set_user_input(0, r, 1, &format!("{r}")).unwrap(); }
        let (view, cx) = cx.add_window_view(|window, cx| SheetView::build(wb, None, "pages".into(), window, cx));
        cx.simulate_resize(size(px(1200.), px(900.)));
        view.update(cx, |v, cx| { v.set_zoom(0.5, cx); v.set_view_mode(ViewMode::PageBreakPreview, cx); });
        cx.update(|window, app| window.draw(app).clear());
        assert!(cx.debug_bounds("page-number-1").is_some());
        let auto = view.update(cx, |v, _| { assert!(v.page_break_preview()); v.wb.page_preview(0).rows[0] });
        assert!(!auto.1);
        // Drag the first automatic break up five rows: it becomes manual there.
        let id: &'static str = Box::leak(format!("page-break-row-{}", auto.0).into_boxed_str());
        let line = cx.debug_bounds(id).expect("break handle on screen");
        let row_h = view.update(cx, |v, _| v.wb.model.get_row_height(0, 2).unwrap() as f32 * v.zoom);
        let to = line.center() - point(px(0.), px(row_h * 5.));
        cx.simulate_mouse_down(line.center(), MouseButton::Left, Modifiers::default());
        cx.simulate_mouse_move(to, MouseButton::Left, Modifiers::default());
        cx.simulate_mouse_up(to, MouseButton::Left, Modifiers::default());
        view.update(cx, |v, cx| {
            let (rb, _) = v.wb.page_breaks(0);
            assert_eq!(rb, vec![auto.0 - 5], "dragged break lands five rows up");
            assert_eq!(v.wb.page_preview(0).rows[0], (auto.0 - 5, true));
            v.undo(cx);
            assert!(v.wb.page_breaks(0).0.is_empty());
            v.set_view_mode(ViewMode::Normal, cx);
            assert!(!v.page_break_preview());
        });
    }
}
