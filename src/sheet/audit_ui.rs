//! 公式审核: 追踪引用 / 从属单元格 arrows, 移去箭头, 显示公式 and the
//! 错误检查 list.

use super::*;
use super::ext::XDialog;
use pureoffice_sheet::audit::{Check, Finding, Source};

/// A tracer arrow: from what is read to the cell that reads it.
#[derive(Clone, Debug, PartialEq)]
pub struct Arrow { pub from: Source, pub to: (u32, i32, i32), pub error: bool }

pub struct ErrorsDialog { pub items: Vec<Finding>, pub sel: usize }

impl SheetView {
    /// 追踪引用单元格: the active cell's sources; again, one level further.
    pub fn trace_precedents(&mut self, cx: &mut Context<Self>) {
        let (r, c) = self.cursor();
        let me = (self.sheet(), r, c);
        let fresh: Vec<(u32, i32, i32)> = if !self.x.arrows.iter().any(|a| a.to == me) { vec![me] } else {
            // The single-cell sources not traced yet.
            let traced: Vec<_> = self.x.arrows.iter().map(|a| a.to).collect();
            self.x.arrows.iter().filter(|a| a.from.range.0 == a.from.range.2 && a.from.range.1 == a.from.range.3).map(|a| (a.from.sheet, a.from.range.0, a.from.range.1)).filter(|t| !traced.contains(t)).collect()
        };
        let mut added = 0;
        for (s, r, c) in fresh {
            for from in self.wb.precedents(s, r, c) {
                let a = Arrow { from, to: (s, r, c), error: self.source_error(from) };
                if !self.x.arrows.contains(&a) { self.x.arrows.push(a); added += 1; }
            }
        }
        if added == 0 { self.note = Some(crate::settings::tr("没有更多可追踪的引用单元格。", "No more precedents to trace.").into()); }
        cx.notify();
    }

    /// 追踪从属单元格: the formulas that read the active cell; again, one level further.
    pub fn trace_dependents(&mut self, cx: &mut Context<Self>) {
        let (r, c) = self.cursor();
        let me = (self.sheet(), r, c);
        let single = |s: &Source| (s.sheet, s.range.0, s.range.1);
        let fresh: Vec<(u32, i32, i32)> = if !self.x.arrows.iter().any(|a| single(&a.from) == me) { vec![me] } else {
            let traced: Vec<_> = self.x.arrows.iter().map(|a| single(&a.from)).collect();
            self.x.arrows.iter().map(|a| a.to).filter(|t| !traced.contains(t)).collect()
        };
        let mut added = 0;
        for (s, r, c) in fresh {
            for to in self.wb.dependents(s, r, c) {
                let from = Source { sheet: s, range: (r, c, r, c) };
                let a = Arrow { from, to, error: self.source_error(from) };
                if !self.x.arrows.contains(&a) { self.x.arrows.push(a); added += 1; }
            }
        }
        if added == 0 { self.note = Some(crate::settings::tr("没有更多可追踪的从属单元格。", "No more dependents to trace.").into()); }
        cx.notify();
    }

    fn source_error(&self, s: Source) -> bool {
        (s.range.0..=s.range.2.min(s.range.0 + 200)).any(|r| (s.range.1..=s.range.3.min(s.range.1 + 50)).any(|c| self.wb.model.get_cell_type(s.sheet, r, c).is_ok_and(|t| t == calc::types::CellType::ErrorValue)))
    }

    /// 移去箭头.
    pub fn remove_arrows(&mut self, cx: &mut Context<Self>) { self.x.arrows.clear(); cx.notify(); }

    /// 显示公式 (per sheet, saved with the file; undoable like a view setting).
    pub fn toggle_show_formulas(&mut self, cx: &mut Context<Self>) {
        let sheet = self.sheet();
        let on = !self.wb.show_formulas(sheet);
        self.wb.set_show_formulas(sheet, on);
        self.changed(cx);
    }

    /// The text a cell shows under 显示公式 (hidden formulas on a protected sheet stay hidden).
    pub fn formula_text(&self, sheet: u32, r: i32, c: i32) -> Option<String> {
        let content = self.wb.model.get_cell_content(sheet, r, c).ok().filter(|t| t.starts_with('='))?;
        (!(self.wb.sheet_protection(sheet).is_some() && self.wb.cell_lock(sheet, r, c).hidden)).then_some(content)
    }

    /// 错误检查.
    pub fn open_error_check(&mut self, cx: &mut Context<Self>) {
        if self.dlg.is_some() { return }
        if !self.settle(cx) { return }
        let items = self.wb.check_errors();
        if items.is_empty() { self.note = Some(crate::settings::tr("已完成对整个工作簿的错误检查。", "The error check is complete for the entire workbook.").into()); return cx.notify() }
        self.dlg = Some(Dlg::X(XDialog::Errors(ErrorsDialog { items, sel: 0 })));
        self.go_to_finding(0, cx);
    }

    fn go_to_finding(&mut self, i: usize, cx: &mut Context<Self>) {
        let Some(Dlg::X(XDialog::Errors(d))) = &mut self.dlg else { return };
        let Some(f) = d.items.get(i).cloned() else { return };
        d.sel = i;
        if self.sheet() != f.sheet { let _ = self.wb.model.set_selected_sheet(f.sheet); }
        self.wb.select((f.row, f.col), (f.row, f.col));
        self.scroll_into_view((f.row, f.col));
        cx.notify();
    }

    pub(super) fn errors_dialog(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let Some(Dlg::X(XDialog::Errors(d))) = &self.dlg else { return div().into_any_element() };
        let tr = crate::settings::tr;
        let names = self.wb.sheet_names();
        let rows: Vec<AnyElement> = d.items.iter().enumerate().map(|(i, f)| {
            let (zh, en) = f.kind.label();
            let why = if f.kind == Check::Error { let (a, b) = pureoffice_sheet::audit::explain(&f.value); format!("{} {}", f.value, tr(a, b)) } else { tr(zh, en).to_string() };
            let at = format!("{}!{}{}", names.get(f.sheet as usize).cloned().unwrap_or_default(), column_name(f.col), f.row);
            let on = i == d.sel;
            div().id(("error-item", i)).debug_selector(move || format!("error-item-{i}")).px(px(8.)).py(px(4.)).rounded(px(4.)).cursor_pointer().flex().gap(px(10.))
                .when(on, |e| e.bg(fluent::checked()))
                .hover(|e| e.bg(fluent::hover()))
                .child(div().w(px(110.)).flex_none().child(at))
                .child(div().flex_1().min_w_0().text_color(if f.kind == Check::Error { crate::theme::Theme::danger() } else { fluent::text() }).child(why))
                .child(div().w(px(140.)).flex_none().overflow_hidden().text_color(fluent::text_secondary()).child(f.content.clone()))
                .on_click(cx.listener(move |v, _, _, cx| v.go_to_finding(i, cx)))
                .into_any_element()
        }).collect();
        let fixable = d.items.get(d.sel).is_some_and(|f| f.kind == Check::NumberAsText);
        div().flex().flex_col().gap(px(8.))
            .child(crate::fd::hint(tr("单击一项跳转到该单元格。", "Click an item to go to its cell.")))
            .child(div().id("error-list").max_h(px(260.)).overflow_y_scroll().flex().flex_col().children(rows))
            .child(div().flex().gap(px(8.))
                .child(crate::fd::chip("error-prev", tr("上一个", "Previous"), false, Family::Sheet).on_click(cx.listener(|v, _, _, cx| { let i = match &v.dlg { Some(Dlg::X(XDialog::Errors(d))) => d.sel.saturating_sub(1), _ => 0 }; v.go_to_finding(i, cx) })))
                .child(crate::fd::chip("error-next", tr("下一个", "Next"), false, Family::Sheet).on_click(cx.listener(|v, _, _, cx| { let i = match &v.dlg { Some(Dlg::X(XDialog::Errors(d))) => (d.sel + 1).min(d.items.len().saturating_sub(1)), _ => 0 }; v.go_to_finding(i, cx) })))
                .child(crate::fd::chip("error-trace", tr("追踪引用", "Trace precedents"), false, Family::Sheet).on_click(cx.listener(|v, _, _, cx| v.trace_precedents(cx))))
                .when(fixable, |b| b.child(crate::fd::chip("error-convert", tr("转换为数字", "Convert to number"), false, Family::Sheet).debug_selector(|| "error-convert".into()).on_click(cx.listener(|v, _, _, cx| v.fix_finding(cx))))))
            .into_any_element()
    }

    fn fix_finding(&mut self, cx: &mut Context<Self>) {
        let Some(Dlg::X(XDialog::Errors(d))) = &self.dlg else { return };
        let Some(f) = d.items.get(d.sel).cloned() else { return };
        // The finding's own cell: the list can move on without moving the cursor.
        if !self.wb.range_editable(f.sheet, (f.row, f.col, f.row, f.col)) { self.refuse(super::protect_ui::Guard::Locked, cx); return }
        if self.wb.convert_text_number(f.sheet, f.row, f.col).is_ok() {
            self.changed(cx);
            if let Some(Dlg::X(XDialog::Errors(d))) = &mut self.dlg { d.items.remove(d.sel); d.sel = d.sel.min(d.items.len().saturating_sub(1)); }
        }
    }

    /// The tracer arrows on this sheet, in grid pixels: (from, to, color,
    /// dashed, box around the source range).
    pub(super) fn arrow_lines(&self, sheet: u32, rows: &[(i32, f32, f32)], cols: &[(i32, f32, f32)]) -> Vec<((f32, f32), (f32, f32), Hsla, bool, Option<Bounds<Pixels>>)> {
        let at = |v: &[(i32, f32, f32)], i: i32| v.iter().find(|e| e.0 == i).map(|e| e.1 + e.2 / 2.).or_else(|| (i < v.first()?.0).then_some(-20.)).or_else(|| v.last().map(|e| e.1 + e.2 + 20.));
        let edge = |v: &[(i32, f32, f32)], a: i32, b: i32| { let inside: Vec<_> = v.iter().filter(|e| e.0 >= a && e.0 <= b).collect(); Some((inside.first()?.1, inside.last().map(|e| e.1 + e.2)?)) };
        let blue: Hsla = fluent::accent(Family::Sheet);
        let red: Hsla = crate::theme::Theme::danger();
        let mut out = vec![];
        for a in &self.x.arrows {
            let (to_here, from_here) = (a.to.0 == sheet, a.from.sheet == sheet);
            if !to_here && !from_here { continue }
            let (r1, c1, r2, c2) = a.from.range;
            let color = if a.error { red } else { blue };
            let to = to_here.then(|| at(cols, a.to.2).zip(at(rows, a.to.1))).flatten();
            let from = from_here.then(|| at(cols, (c1 + c2) / 2).zip(at(rows, (r1 + r2) / 2))).flatten();
            let boxed = (from_here && (r1, c1) != (r2, c2)).then(|| edge(rows, r1, r2).zip(edge(cols, c1, c2)).map(|((y0, y1), (x0, x1))| Bounds::new(point(px(x0), px(y0)), size(px(x1 - x0), px(y1 - y0))))).flatten();
            match (from, to) {
                (Some(f), Some(t)) => out.push((f, t, color, false, boxed)),
                // Another sheet: a dashed black arrow from / to a sheet mark beside the cell.
                (None, Some(t)) => out.push(((t.0 - 60., t.1 - 30.), t, fluent::text(), true, None)),
                (Some(f), None) => out.push((f, (f.0 + 60., f.1 + 30.), fluent::text(), true, boxed)),
                _ => {}
            }
        }
        out
    }
}

/// Paints tracer arrows: a dot at the source, a line, an arrow head at the target.
pub(super) fn paint_arrows(lines: &[((f32, f32), (f32, f32), Hsla, bool, Option<Bounds<Pixels>>)], origin: Point<Pixels>, window: &mut Window) {
    for &(from, to, color, dashed, boxed) in lines {
        if let Some(b) = boxed { window.paint_quad(gpui::outline(Bounds::new(origin + b.origin, b.size), color, BorderStyle::Solid)); }
        let p = |x: f32, y: f32| origin + point(px(x), px(y));
        let (dx, dy) = (to.0 - from.0, to.1 - from.1);
        let len = (dx * dx + dy * dy).sqrt().max(1.);
        let (ux, uy) = (dx / len, dy / len);
        let head = (to.0 - ux * 8., to.1 - uy * 8.);
        // The shaft, dashed for another sheet.
        let segs: Vec<(f32, f32)> = if dashed { let n = (len / 6.) as i32; (0..n).step_by(2).map(|i| (i as f32 * 6., ((i + 1) as f32 * 6.).min(len - 8.))).filter(|s| s.1 > s.0).collect() } else { vec![(0., len - 8.)] };
        for (a, b) in segs {
            let mut path = PathBuilder::stroke(px(1.5));
            path.move_to(p(from.0 + ux * a, from.1 + uy * a));
            path.line_to(p(from.0 + ux * b, from.1 + uy * b));
            if let Ok(path) = path.build() { window.paint_path(path, color); }
        }
        let mut tip = PathBuilder::fill();
        tip.move_to(p(to.0, to.1));
        tip.line_to(p(head.0 - uy * 4., head.1 + ux * 4.));
        tip.line_to(p(head.0 + uy * 4., head.1 - ux * 4.));
        tip.close();
        if let Ok(path) = tip.build() { window.paint_path(path, color); }
        if dashed {
            // The sheet mark at the far end.
            let m = if from.0 < to.0 { from } else { to };
            window.paint_quad(gpui::outline(Bounds::new(p(m.0 - 7., m.1 - 5.), size(px(14.), px(10.))), color, BorderStyle::Solid));
        } else {
            let mut dot = PathBuilder::fill();
            let (x, y) = from;
            dot.move_to(p(x + 3., y));
            for k in 1..8 { let t = k as f32 * std::f32::consts::PI / 4.; dot.line_to(p(x + 3. * t.cos(), y + 3. * t.sin())); }
            dot.close();
            if let Ok(path) = dot.build() { window.paint_path(path, color); }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::{Dlg, SheetView};
    use super::super::ext::XDialog;
    use gpui::Modifiers;

    fn book() -> pureoffice_sheet::Workbook {
        let mut wb = pureoffice_sheet::Workbook::new("Audit");
        for (r, c, v) in [(1, 1, "1"), (2, 1, "2"), (3, 1, "=SUM(A1:A2)"), (1, 2, "=A3*2"), (2, 2, "=1/0"), (4, 1, "'12")] { wb.model.set_user_input(0, r, c, v).unwrap(); }
        wb.model.evaluate();
        wb
    }

    #[gpui::test]
    fn trace_arrows_show_formulas_and_error_check(cx: &mut gpui::TestAppContext) {
        cx.update(crate::input::bind_keys);
        cx.update(super::super::bind_keys);
        let (view, cx) = cx.add_window_view(|window, cx| SheetView::build(book(), None, "Audit".into(), window, cx));
        cx.simulate_resize(gpui::size(gpui::px(1200.), gpui::px(800.)));
        view.update(cx, |v, cx| {
            v.wb.select((1, 2), (1, 2));
            v.trace_precedents(cx);
            assert_eq!(v.x.arrows.iter().map(|a| (a.from.range, a.to)).collect::<Vec<_>>(), [((3, 1, 3, 1), (0, 1, 2))]);
            // Again: one level further back.
            v.trace_precedents(cx);
            assert_eq!(v.x.arrows.len(), 2);
            assert_eq!(v.x.arrows[1].from.range, (1, 1, 2, 1));
            let lines = v.arrow_lines(0, &[(1, 0., 20.), (2, 20., 20.), (3, 40., 20.)], &[(1, 0., 90.), (2, 90., 90.)]);
            assert_eq!(lines.len(), 2);
            assert!(lines[1].4.is_some(), "a range source gets a box");
            v.remove_arrows(cx);
            assert!(v.x.arrows.is_empty());
            v.wb.select((1, 1), (1, 1));
            v.trace_dependents(cx);
            assert_eq!(v.x.arrows.iter().map(|a| a.to).collect::<Vec<_>>(), [(0, 3, 1)]);
            v.trace_dependents(cx);
            assert_eq!(v.x.arrows.iter().map(|a| a.to).collect::<Vec<_>>(), [(0, 3, 1), (0, 1, 2)]);
            v.toggle_show_formulas(cx);
            assert!(v.wb.show_formulas(0));
            assert_eq!(v.formula_text(0, 3, 1).as_deref(), Some("=SUM(A1:A2)"));
            v.undo(cx);
            assert!(!v.wb.show_formulas(0));
        });
        cx.update(|window, app| window.draw(app).clear());
        view.update(cx, |v, cx| v.open_error_check(cx));
        cx.update(|window, app| window.draw(app).clear());
        view.update(cx, |v, _| {
            let Some(Dlg::X(XDialog::Errors(d))) = &v.dlg else { panic!("no error list") };
            assert_eq!(d.items.iter().map(|f| (f.row, f.col)).collect::<Vec<_>>(), [(2, 2), (4, 1)]);
            assert_eq!(v.cursor(), (2, 2));
        });
        let b = cx.debug_bounds("error-item-1").expect("second finding on screen");
        cx.simulate_click(b.center(), Modifiers::default());
        cx.update(|window, app| window.draw(app).clear());
        view.update(cx, |v, _| { let Some(Dlg::X(XDialog::Errors(d))) = &v.dlg else { panic!("dialog closed") }; assert_eq!((d.sel, v.cursor()), (1, (4, 1)), "{b:?}"); });
        let b = cx.debug_bounds("error-convert").expect("convert button for a text number");
        cx.simulate_click(b.center(), Modifiers::default());
        view.update(cx, |v, _| {
            assert_eq!(v.cursor(), (4, 1));
            assert_eq!(v.wb.model.get_cell_type(0, 4, 1).unwrap(), pureoffice_sheet::calc::types::CellType::Number);
        });
        // On a protected sheet, converting moves the list on but not the cursor:
        // the next conversion is checked against its own (locked) cell.
        view.update(cx, |v, cx| {
            use pureoffice_sheet::protection::{CellLock, SheetProtection};
            v.wb.model.set_user_input(0, 6, 1, "'8").unwrap();
            v.wb.model.set_user_input(0, 7, 1, "'9").unwrap();
            v.wb.set_cell_lock(0, (6, 1, 6, 1), CellLock { locked: false, hidden: false });
            v.wb.protect_sheet(0, "", SheetProtection::new("").protected);
            v.wb.model.evaluate();
            v.dlg = None;
            v.open_error_check(cx);
            v.go_to_finding(1, cx);
            assert_eq!(v.cursor(), (6, 1));
            v.fix_finding(cx);
            assert_eq!(v.wb.model.get_cell_type(0, 6, 1).unwrap(), pureoffice_sheet::calc::types::CellType::Number);
            v.fix_finding(cx);
            assert_eq!(v.wb.model.get_cell_content(0, 7, 1).unwrap(), "'9", "the locked cell stays text");
            assert!(v.note.is_some());
        });
    }
}
