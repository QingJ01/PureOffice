//! 迷你图: the 创建迷你图 dialog, the 迷你图 tab and painting in the grid.

use super::*;
use super::ext::XDialog;
use super::protect_ui::Guard;
use pureoffice_sheet::sparklines::{SparkKind, SparkMark, SparkPoint};

pub struct SparkDialog { kind: SparkKind, data: Entity<TextField>, at: Entity<TextField>, error: Option<SharedString> }

fn abs_ref((r1, c1, r2, c2): (i32, i32, i32, i32)) -> String {
    let one = |r: i32, c: i32| format!("${}${r}", column_name(c));
    if (r1, c1) == (r2, c2) { one(r1, c1) } else { format!("{}:{}", one(r1, c1), one(r2, c2)) }
}

impl SheetView {
    /// The sparkline group under the cursor.
    pub fn current_spark(&self) -> Option<usize> { let (r, c) = self.cursor(); self.wb.sparkline_at(self.sheet(), r, c).map(|x| x.0) }

    /// 插入迷你图: the data is the selection; the location defaults to the
    /// column right of it (one sparkline per row).
    pub fn open_sparklines(&mut self, kind: SparkKind, window: &mut Window, cx: &mut Context<Self>) {
        if self.dlg.is_some() || self.refuse(Guard::Locked, cx) { return }
        if !self.settle(cx) { return }
        let (r1, c1, r2, c2) = self.wb.selection();
        let at = if (r1, c1) == (r2, c2) { String::new() } else { abs_ref((r1, c2 + 1, r2, c2 + 1)) };
        let data = self.x_field("$A$1:$D$4", &abs_ref((r1, c1, r2, c2)), window, cx);
        let at = self.x_field("$E$1:$E$4", &at, window, cx);
        window.focus(&at.focus_handle(cx));
        self.dlg = Some(Dlg::X(XDialog::Spark(SparkDialog { kind, data, at, error: None })));
        cx.notify();
    }

    pub(super) fn spark_dialog(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let Some(Dlg::X(XDialog::Spark(d))) = &self.dlg else { return div().into_any_element() };
        let tr = crate::settings::tr;
        let kinds = crate::fd::segments().children(SparkKind::ALL.iter().enumerate().map(|(i, &k)| { let (zh, en) = k.label(); crate::fd::segment(("spark-kind", i), tr(zh, en), d.kind == k, Family::Sheet).debug_selector(move || format!("spark-kind-{i}"))
            .on_click(cx.listener(move |v, _, _, cx| { if let Some(Dlg::X(XDialog::Spark(d))) = &mut v.dlg { d.kind = k; } cx.notify(); })) }));
        div().flex().flex_col().gap(px(10.))
            .child(kinds)
            .child(crate::fd::field(tr("数据范围", "Data range"), crate::fd::input(&d.data)))
            .child(crate::fd::field(tr("位置范围", "Location range"), crate::fd::input(&d.at)))
            .children(d.error.clone().map(crate::fd::error))
            .into_any_element()
    }

    pub(super) fn apply_sparklines(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Dlg::X(XDialog::Spark(d))) = &self.dlg else { return };
        let (data, at, kind) = (d.data.read(cx).text.clone(), d.at.read(cx).text.clone(), d.kind);
        let sheet = self.sheet();
        let tr = crate::settings::tr;
        let result = (|| {
            let data = self.wb.parse_area(&data, sheet).ok_or(tr("数据范围无效。", "The data range is not valid.").to_string())?;
            let (s, at) = self.wb.parse_area(&at, sheet).ok_or(tr("位置范围无效。", "The location range is not valid.").to_string())?;
            if s != sheet { return Err(tr("位置范围必须在当前工作表上。", "The location must be on this sheet.").to_string()) }
            self.wb.add_sparklines(sheet, kind, data, at)
        })();
        match result {
            Ok(_) => { self.close_dlg(window, cx); self.changed(cx); }
            Err(e) => { if let Some(Dlg::X(XDialog::Spark(d))) = &mut self.dlg { d.error = Some(e.into()); } cx.notify(); }
        }
    }

    pub fn spark_kind(&mut self, kind: SparkKind, cx: &mut Context<Self>) {
        let Some(g) = self.current_spark() else { return };
        if self.refuse(Guard::Locked, cx) { return }
        self.wb.set_spark_kind(g, kind);
        self.changed(cx);
    }

    pub fn spark_point(&mut self, p: SparkPoint, cx: &mut Context<Self>) {
        let Some(g) = self.current_spark() else { return };
        if self.refuse(Guard::Locked, cx) { return }
        let on = !self.wb.x.sparklines[g].has(p);
        self.wb.set_spark_point(g, p, on);
        self.changed(cx);
    }

    pub fn spark_color(&mut self, series: bool, color: Option<u32>, cx: &mut Context<Self>) {
        let Some(g) = self.current_spark() else { return };
        if self.refuse(Guard::Locked, cx) { return }
        self.wb.set_spark_color(g, series, color.unwrap_or(if series { 0x376092 } else { 0xD00000 }));
        self.changed(cx);
    }

    /// 清除 the sparklines in the selection.
    pub fn clear_sparks(&mut self, cx: &mut Context<Self>) {
        if self.refuse(Guard::Locked, cx) { return }
        let (sheet, sel) = (self.sheet(), self.wb.selection());
        if self.wb.clear_sparklines(sheet, sel) { self.changed(cx) }
    }
}

/// Paints a cell's sparkline marks into `b` (grid pixels).
pub(super) fn paint_sparks(list: &[(Bounds<Pixels>, Vec<SparkMark>)], origin: Point<Pixels>, window: &mut Window) {
    for (b, marks) in list {
        let (x0, y0, w, h) = (f32::from(b.origin.x), f32::from(b.origin.y), f32::from(b.size.width), f32::from(b.size.height));
        let p = |x: f32, y: f32| origin + point(px(x0 + x * w), px(y0 + y * h));
        for m in marks {
            match m {
                SparkMark::Line(pts, c) => {
                    if pts.len() < 2 { continue }
                    let mut path = PathBuilder::stroke(px(1.25));
                    for (i, &(x, y)) in pts.iter().enumerate() { if i == 0 { path.move_to(p(x, y)) } else { path.line_to(p(x, y)) } }
                    if let Ok(path) = path.build() { window.paint_path(path, rgb(*c)); }
                }
                SparkMark::Bar(x, y, bw, bh, c) => window.paint_quad(fill(Bounds::new(p(*x, *y), size(px(bw * w), px((bh * h).max(1.)))), rgb(*c))),
                SparkMark::Dot(x, y, c) => window.paint_quad(fill(Bounds::new(p(*x, *y) - point(px(2.), px(2.)), size(px(4.), px(4.))), rgb(*c)).corner_radii(px(2.))),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::{Dlg, SheetView};
    use super::super::ext::XDialog;
    use gpui::Modifiers;
    use pureoffice_sheet::sparklines::{SparkKind, SparkPoint};

    #[gpui::test]
    fn insert_sparklines_switch_kind_points_and_clear(cx: &mut gpui::TestAppContext) {
        cx.update(crate::input::bind_keys);
        cx.update(super::super::bind_keys);
        let mut wb = pureoffice_sheet::Workbook::new("Spark");
        for r in 1..=3 { for c in 1..=4 { wb.model.set_user_input(0, r, c, &((r * c) % 5 - 1).to_string()).unwrap(); } }
        wb.model.evaluate();
        let (view, cx) = cx.add_window_view(|window, cx| SheetView::build(wb, None, "Spark".into(), window, cx));
        cx.simulate_resize(gpui::size(gpui::px(1200.), gpui::px(800.)));
        cx.update(|window, app| view.update(app, |v, cx| { v.wb.select((1, 1), (3, 4)); v.open_sparklines(SparkKind::Line, window, cx); }));
        view.update(cx, |v, cx| { let Some(Dlg::X(XDialog::Spark(d))) = &v.dlg else { panic!() }; assert_eq!((d.data.read(cx).text.as_str(), d.at.read(cx).text.as_str()), ("$A$1:$D$3", "$E$1:$E$3")); });
        cx.update(|window, app| window.draw(app).clear());
        let b = cx.debug_bounds("spark-kind-1").unwrap();
        cx.simulate_click(b.center(), Modifiers::default());
        cx.update(|window, app| window.draw(app).clear());
        let b = cx.debug_bounds("sheet-dialog-confirm").unwrap();
        cx.simulate_click(b.center(), Modifiers::default());
        view.update(cx, |v, cx| {
            assert!(v.dlg.is_none());
            assert_eq!((v.wb.x.sparklines.len(), v.wb.x.sparklines[0].lines.len(), v.wb.x.sparklines[0].kind), (1, 3, SparkKind::Column));
            v.wb.select((2, 5), (2, 5));
            assert_eq!(v.current_spark(), Some(0));
            v.spark_kind(SparkKind::WinLoss, cx);
            v.spark_point(SparkPoint::Negative, cx);
            v.spark_color(true, Some(0x00AA00), cx);
            assert!(v.wb.x.sparklines[0].has(SparkPoint::Negative) && v.wb.x.sparklines[0].kind == SparkKind::WinLoss);
            v.undo(cx);
            assert_eq!(v.wb.x.sparklines[0].color("colorSeries"), Some(&pureoffice_sheet::sparklines::SparkColor::Rgb(0x376092)));
        });
        cx.update(|window, app| window.draw(app).clear());
        view.update(cx, |v, cx| {
            v.wb.select((1, 5), (2, 5));
            v.clear_sparks(cx);
            assert_eq!(v.wb.x.sparklines[0].lines.len(), 1);
        });
    }
}
