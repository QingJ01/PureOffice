//! 插入 › 图片 / 形状 / 文本框 on the grid: drawn over the cells per frozen
//! pane, dragged and resized like charts, 形状格式 recolours them, a
//! double-click edits a shape's text, Delete removes the selected one.

use super::*;
use super::ext::XDialog;
use pureoffice_sheet::drawings::{DrawKind, Drawing, ShapeKind, text_color};
use pureoffice_sheet::{ChartAnchor, ChartRect};
use std::sync::Arc;

pub struct DrawDrag { index: usize, start: (f64, f64), rect: ChartRect, anchor: ChartAnchor, resize: bool }

pub struct ShapeTextDialog { index: usize, text: Entity<TextField> }

fn decode(bytes: &[u8]) -> Option<Arc<RenderImage>> {
    let mut buf = image::load_from_memory(bytes).ok()?.into_rgba8();
    for p in buf.pixels_mut() { p.0.swap(0, 2); }
    Some(Arc::new(RenderImage::new(vec![image::Frame::new(buf)])))
}

impl SheetView {
    /// The picked picture or shape, when it is on the sheet that shows.
    fn picked_drawing(&self) -> Option<usize> {
        let i = self.x.drawing?;
        (self.wb.x.drawings.get(i)?.sheet == self.wb.sheet_name(self.sheet())?).then_some(i)
    }
    pub fn drawing_selected(&self) -> bool { self.picked_drawing().is_some() }
    fn selected_drawing(&self) -> Option<&Drawing> { self.wb.x.drawings.get(self.picked_drawing()?) }
    pub fn shape_selected(&self) -> bool { self.selected_drawing().is_some_and(|d| !d.is_picture()) }

    /// 插入 › 图片: pick a file (the harness answers `pick` first).
    pub fn pick_picture(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.refuse(super::protect_ui::Guard::Objects, cx) { return; }
        self.commit(cx);
        if let Some(p) = crate::devtools::take_pick().and_then(|paths| paths.into_iter().next()) { self.insert_picture_path(&p, cx); return; }
        let rx = cx.prompt_for_paths(PathPromptOptions { files: true, directories: false, multiple: false, prompt: Some(crate::settings::tr("插入图片", "Insert picture").into()), extensions: None });
        cx.spawn_in(window, async move |this, cx| {
            if let Ok(Ok(Some(paths))) = rx.await && let Some(p) = paths.into_iter().next() {
                let _ = this.update_in(cx, |v, _, cx| v.insert_picture_path(&p, cx));
            }
        }).detach();
    }

    fn insert_picture_path(&mut self, p: &std::path::Path, cx: &mut Context<Self>) {
        let ext = p.extension().and_then(|e| e.to_str()).unwrap_or("png").to_ascii_lowercase();
        match std::fs::read(p) { Ok(bytes) => self.insert_picture(bytes, &ext, cx), Err(e) => { self.note = Some(e.to_string().into()); cx.notify(); } }
    }

    pub fn insert_picture(&mut self, bytes: Vec<u8>, ext: &str, cx: &mut Context<Self>) {
        if self.refuse(super::protect_ui::Guard::Objects, cx) { return; }
        let dims = image::ImageReader::new(std::io::Cursor::new(&bytes)).with_guessed_format().ok().and_then(|r| r.into_dimensions().ok());
        let ok = matches!(ext, "png" | "jpg" | "jpeg" | "gif" | "bmp");
        let (Some((w, h)), true) = (dims, ok) else { self.note = Some(crate::settings::tr("无法识别此图片（支持 PNG、JPEG、GIF、BMP）", "Unrecognized picture (PNG, JPEG, GIF and BMP are supported)").into()); cx.notify(); return };
        let sheet = self.sheet();
        if let Some(i) = self.wb.add_picture(sheet, bytes, ext, (w as f64, h as f64)) { self.select_drawing(i, cx); self.changed(cx); }
    }

    pub fn insert_shape(&mut self, kind: ShapeKind, cx: &mut Context<Self>) {
        if self.refuse(super::protect_ui::Guard::Objects, cx) { return; }
        self.commit(cx);
        let sheet = self.sheet();
        if let Some(i) = self.wb.add_shape(sheet, kind) { self.select_drawing(i, cx); self.changed(cx); }
    }

    fn select_drawing(&mut self, i: usize, cx: &mut Context<Self>) {
        self.x.drawing = Some(i);
        self.x.slicer = None;
        self.chart_index = None;
        // 形状格式 comes up as the contextual tab.
        if let Some(t) = super::ribbon::ribbon().tabs.iter().position(|t| t.id == "sh-tab-shape") { self.ribbon.tab = t; }
        cx.notify();
    }

    pub fn delete_drawing(&mut self, cx: &mut Context<Self>) {
        if self.refuse(super::protect_ui::Guard::Objects, cx) { return; }
        let Some(i) = self.picked_drawing() else { return };
        self.x.drawing = None;
        if self.wb.remove_drawing(i) { self.changed(cx); }
    }

    pub fn set_drawing_color(&mut self, line: bool, c: Option<u32>, cx: &mut Context<Self>) {
        if self.refuse(super::protect_ui::Guard::Objects, cx) { return; }
        let Some(d) = self.picked_drawing().and_then(|i| self.wb.x.drawings.get_mut(i)) else { return };
        if d.is_picture() { return }
        if line { d.line = c } else { d.fill = c }
        self.changed(cx);
    }

    pub fn open_shape_text(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.refuse(super::protect_ui::Guard::Objects, cx) { return; }
        let Some(i) = self.picked_drawing() else { return };
        let Some(d) = self.wb.x.drawings.get(i) else { return };
        if d.is_picture() || d.shape() == Some(ShapeKind::Line) { return }
        let text = d.text.clone();
        let field = cx.new(|cx| { let mut f = TextField::new(crate::settings::tr("形状中的文字", "Text in the shape"), cx); f.multiline = true; f.wrap = true; f.spell = Some(|_| true); f.set_text(&text, cx); f });
        self._subs.push(cx.subscribe_in(&field, window, |v, _, ev: &TextFieldEvent, w, cx| if let TextFieldEvent::Cancel = ev { v.close_dlg(w, cx) }));
        window.focus(&field.focus_handle(cx));
        self.dlg = Some(Dlg::X(XDialog::ShapeText(ShapeTextDialog { index: i, text: field })));
        cx.notify();
    }

    pub(super) fn shape_text_dialog(&mut self, _cx: &mut Context<Self>) -> AnyElement {
        let Some(Dlg::X(XDialog::ShapeText(d))) = &self.dlg else { return div().into_any_element() };
        div().flex().flex_col().gap(px(8.)).child(crate::fd::text_area(&d.text, 120.)).into_any_element()
    }

    pub(super) fn apply_shape_text(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Dlg::X(XDialog::ShapeText(d))) = &self.dlg else { return };
        let (i, text) = (d.index, d.text.read(cx).text.clone());
        self.close_dlg(window, cx);
        if let Some(d) = self.wb.x.drawings.get_mut(i) && d.text != text { d.text = text; self.changed(cx); }
    }

    fn begin_drawing_drag(&mut self, i: usize, resize: bool, position: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        if self.refuse(super::protect_ui::Guard::Objects, cx) { return; }
        self.commit(cx);
        let Some(d) = self.wb.x.drawings.get(i) else { return };
        let Some(rect) = self.wb.drawing_rect(d) else { return };
        self.x.draw_drag = Some(DrawDrag { index: i, start: self.chart_world_point(position), rect, anchor: d.anchor, resize });
        self.select_drawing(i, cx);
        self.dragging = false;
        window.focus(&self.field.focus_handle(cx));
        window.prevent_default();
        cx.stop_propagation();
    }

    /// The grid's captured mouse move while a drawing is dragged.
    pub(super) fn move_drawing_drag(&mut self, ev: &MouseMoveEvent, cx: &mut Context<Self>) -> bool {
        if self.x.slicer_drag.is_some() { return self.move_slicer_drag(ev, cx) }
        if self.x.break_drag.is_some() { return self.move_break_drag(ev, cx) }
        if self.x.draw_drag.is_none() { return false }
        if ev.pressed_button != Some(MouseButton::Left) { self.finish_drawing_drag(cx); return true; }
        let Some(d) = &self.x.draw_drag else { return false };
        let p = self.chart_world_point(ev.position);
        let (dx, dy) = (p.0 - d.start.0, p.1 - d.start.1);
        let mut r = d.rect;
        if d.resize { r.width = (r.width + dx).max(8.); r.height = (r.height + dy).max(if self.wb.x.drawings.get(d.index).and_then(|d| d.shape()) == Some(ShapeKind::Line) { 0. } else { 8. }); } else { r.x = (r.x + dx).max(0.); r.y = (r.y + dy).max(0.); }
        let i = d.index;
        if self.wb.set_drawing_rect(i, r).is_err() { return true }
        cx.notify();
        true
    }

    pub(super) fn finish_drawing_drag(&mut self, cx: &mut Context<Self>) -> bool {
        if self.x.slicer_drag.is_some() { return self.finish_slicer_drag(cx) }
        if self.x.break_drag.is_some() { return self.finish_break_drag(cx) }
        let Some(d) = self.x.draw_drag.take() else { return false };
        if self.wb.x.drawings.get(d.index).is_some_and(|x| x.anchor != d.anchor) { self.changed(cx); } else { cx.notify(); }
        true
    }

    pub(super) fn cancel_drawing(&mut self, cx: &mut Context<Self>) -> bool {
        if self.x.slicer.take().is_some() { self.x.slicer_drag = None; cx.notify(); return true; }
        if let Some(d) = self.x.draw_drag.take() { if let Some(x) = self.wb.x.drawings.get_mut(d.index) { x.anchor = d.anchor; } cx.notify(); return true; }
        if self.x.drawing.take().is_some() { cx.notify(); return true; }
        false
    }

    fn drawing_image(&mut self, d: &Drawing) -> Option<Arc<RenderImage>> {
        let DrawKind::Picture { data, .. } = &d.kind else { return None };
        let key = (Arc::as_ptr(&data.0) as usize, data.0.len());
        self.x.images.entry(key).or_insert_with(|| decode(&data.0)).clone()
    }

    pub(super) fn floating_drawings(&mut self, cols: &[(i32, f32, f32)], rows: &[(i32, f32, f32)], width: f32, height: f32, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let sheet = self.sheet(); let name = self.wb.sheet_name(sheet).unwrap_or_default();
        if !self.wb.x.drawings.iter().any(|d| d.sheet == name) { return vec![] }
        let z = self.zoom;
        let accent = fluent::accent(Family::Sheet);
        let list: Vec<(usize, Drawing, ChartRect)> = self.wb.x.drawings.iter().enumerate().filter(|(_, d)| d.sheet == name).filter_map(|(i, d)| Some((i, d.clone(), self.wb.drawing_rect(d)?))).collect();
        let images: Vec<Option<Arc<RenderImage>>> = list.iter().map(|(_, d, _)| self.drawing_image(d)).collect();
        let mut panes = vec![];
        for (q, (left, top, w, h, wx, wy)) in self.pane_quads(cols, rows, width, height).into_iter().enumerate() {
            if w <= 0. || h <= 0. { continue }
            let mut items = vec![];
            for ((i, d, r), image) in list.iter().zip(&images) {
                let (i, line) = (*i, d.shape() == Some(ShapeKind::Line));
                let (x, y, dw, dh) = (((r.x - wx) as f32) * z, ((r.y - wy) as f32) * z, r.width as f32 * z, r.height as f32 * z);
                if x + dw < 0. || y + dh < 0. || x > w || y > h { continue }
                let selected = self.x.drawing == Some(i);
                // A flat line still needs something to grab.
                let pad = if line { 4. } else { 0. };
                let mut el = div().id(("sheet-drawing", i * 4 + q)).debug_selector(move || format!("sheet-drawing-{i}")).absolute().left(px(x - pad)).top(px(y - pad)).w(px(dw + 2. * pad)).h(px(dh + 2. * pad)).occlude().cursor_move();
                let inner = div().absolute().left(px(pad)).top(px(pad)).w(px(dw)).h(px(dh));
                let body = match &d.kind {
                    DrawKind::Picture { .. } => match image { Some(img) => inner.child(gpui::img(ImageSource::Render(img.clone())).object_fit(ObjectFit::Fill).size_full()).into_any_element(), None => inner.bg(fluent::hover()).border_1().border_color(fluent::stroke()).into_any_element() },
                    DrawKind::Shape(kind @ (ShapeKind::Arrow | ShapeKind::Line)) => {
                        let (kind, fill, stroke, flip) = (*kind, d.fill, d.line, d.flip);
                        inner.child(canvas(|_, _, _| {}, move |b, _, window, _| {
                            let o = b.origin; let (bw, bh) = (f32::from(b.size.width), f32::from(b.size.height));
                            let at = |x: f32, y: f32| o + point(px(x), px(y));
                            if kind == ShapeKind::Line {
                                let Some(c) = stroke else { return };
                                let mut p = PathBuilder::stroke(px((1.5 * z).max(1.)));
                                if flip { p.move_to(at(0., bh)); p.line_to(at(bw, 0.)); } else { p.move_to(at(0., 0.)); p.line_to(at(bw, bh)); }
                                if let Ok(p) = p.build() { window.paint_path(p, rgb(c)); }
                                return;
                            }
                            let head = bw.min(bh) * 0.5; let pts = [(0., bh * 0.25), (bw - head, bh * 0.25), (bw - head, 0.), (bw, bh * 0.5), (bw - head, bh), (bw - head, bh * 0.75), (0., bh * 0.75)];
                            if let Some(c) = fill { let mut p = PathBuilder::fill(); p.move_to(at(pts[0].0, pts[0].1)); for (x, y) in &pts[1..] { p.line_to(at(*x, *y)); } p.close(); if let Ok(p) = p.build() { window.paint_path(p, rgb(c)); } }
                            if let Some(c) = stroke { let mut p = PathBuilder::stroke(px(z.max(1.))); p.move_to(at(pts[0].0, pts[0].1)); for (x, y) in &pts[1..] { p.line_to(at(*x, *y)); } p.close(); if let Ok(p) = p.build() { window.paint_path(p, rgb(c)); } }
                        }).size_full()).child(div().absolute().inset_0().flex().items_center().justify_center().text_size(px(11. * z)).text_color(rgb(text_color(fill))).child(d.text.clone())).into_any_element()
                    }
                    DrawKind::Shape(kind) => {
                        let mut s = inner.flex().overflow_hidden().px(px(4. * z)).text_size(px(11. * z)).text_color(rgb(text_color(d.fill)));
                        if let Some(c) = d.fill { s = s.bg(rgb(c)); }
                        if let Some(c) = d.line { s = s.border_1().border_color(rgb(c)); }
                        s = match kind { ShapeKind::Ellipse => s.rounded_full(), ShapeKind::RoundRect => s.rounded(px(dw.min(dh) * 0.16)), _ => s };
                        s = if *kind == ShapeKind::TextBox { s.items_start().justify_start().py(px(2. * z)) } else { s.items_center().justify_center() };
                        s.child(div().whitespace_normal().when(*kind != ShapeKind::TextBox, |d| d.text_center()).child(d.text.clone())).into_any_element()
                    }
                };
                el = el.child(body);
                if selected {
                    el = el.child(div().absolute().inset_0().border_1().border_color(accent))
                        .child(div().id(("drawing-resize", i * 4 + q)).debug_selector(move || format!("sheet-drawing-resize-{i}")).absolute().right_0().bottom_0().size(px(10.)).bg(accent).cursor(CursorStyle::ResizeUpLeftDownRight)
                            .on_mouse_down(MouseButton::Left, cx.listener(move |v, ev: &MouseDownEvent, window, cx| v.begin_drawing_drag(i, true, ev.position, window, cx))));
                }
                items.push(el
                    .on_scroll_wheel(cx.listener(|v, ev, _, cx| { v.scroll_grid(ev, cx); cx.stop_propagation(); }))
                    .on_mouse_down(MouseButton::Left, cx.listener(move |v, ev: &MouseDownEvent, window, cx| {
                        if ev.click_count >= 2 { v.select_drawing(i, cx); v.open_shape_text(window, cx); window.prevent_default(); cx.stop_propagation(); }
                        else { v.begin_drawing_drag(i, false, ev.position, window, cx); }
                    })).into_any_element());
            }
            if !items.is_empty() { panes.push(div().absolute().left(px(left)).top(px(top)).w(px(w)).h(px(h)).overflow_hidden().children(items).into_any_element()); }
        }
        panes
    }
}

#[cfg(test)]
mod tests {
    use super::SheetView;
    use gpui::{Entity, Focusable as _, Modifiers, MouseButton, TestAppContext, VisualTestContext, point, px, size};
    use pureoffice_sheet::Workbook;
    use pureoffice_sheet::drawings::ShapeKind;

    fn view(cx: &mut TestAppContext) -> (Entity<SheetView>, &mut VisualTestContext) {
        cx.update(crate::input::bind_keys); cx.update(super::super::bind_keys);
        let (view, cx) = cx.add_window_view(|window, cx| SheetView::build(Workbook::new("draw"), None, "draw".into(), window, cx));
        cx.simulate_resize(size(px(1000.), px(700.)));
        cx.update(|window, app| window.draw(app).clear());
        (view, cx)
    }

    #[gpui::test]
    fn insert_drag_recolor_delete_and_undo(cx: &mut TestAppContext) {
        let (view, cx) = view(cx);
        cx.update(|window, app| view.update(app, |v, cx| { v.wb.select((2, 2), (2, 2)); window.focus(&v.field.focus_handle(cx)); v.insert_shape(ShapeKind::Rect, cx); }));
        cx.update(|window, app| window.draw(app).clear());
        let before = view.update(cx, |v, _| v.wb.drawing_rect(&v.wb.x.drawings[0]).unwrap());
        let b = cx.debug_bounds("sheet-drawing-0").expect("drawing drawn");
        let from = b.center();
        cx.simulate_mouse_down(from, MouseButton::Left, Modifiers::default());
        cx.simulate_mouse_move(from + point(px(90.), px(50.)), Some(MouseButton::Left), Modifiers::default());
        cx.simulate_mouse_up(from + point(px(90.), px(50.)), MouseButton::Left, Modifiers::default());
        view.update(cx, |v, cx| {
            let r = v.wb.drawing_rect(&v.wb.x.drawings[0]).unwrap();
            assert_eq!((r.x, r.y), (before.x + 90., before.y + 50.));
            v.set_drawing_color(false, Some(0x00FF00), cx);
            assert_eq!(v.wb.x.drawings[0].fill, Some(0x00FF00));
        });
        cx.update(|window, app| window.draw(app).clear());
        cx.simulate_keystrokes("delete");
        view.update(cx, |v, cx| { assert!(v.wb.x.drawings.is_empty()); v.undo(cx); assert_eq!(v.wb.x.drawings.first().map(|d| d.fill), Some(Some(0x00FF00)), "{:?}", v.wb.x.drawings); v.undo(cx); assert_eq!(v.wb.x.drawings[0].fill, Some(0x4472C4)); v.undo(cx); assert_eq!(v.wb.drawing_rect(&v.wb.x.drawings[0]).unwrap().x, before.x); });
    }

    /// Delete never reaches a shape on a sheet that isn't showing, whichever way the other one came up.
    #[gpui::test]
    fn another_sheet_starts_without_a_picked_shape(cx: &mut TestAppContext) {
        let (view, cx) = view(cx);
        cx.update(|window, app| view.update(app, |v, cx| {
            v.wb.model.set_user_input(0, 1, 1, "x").unwrap();v.changed(cx);
            v.add_sheet(cx);
            v.wb.model.set_user_input(1, 1, 1, "y").unwrap();v.changed(cx);
            v.show_sheet(0);
            window.focus(&v.field.focus_handle(cx));
            v.insert_shape(ShapeKind::Rect, cx);
            assert!(v.drawing_selected());
            v.wb.set_defined_name(None, "Far", None, "=Sheet2!$A$1").unwrap();v.changed(cx);
        }));
        let cell = |v: &SheetView, s: u32| v.wb.model.get_cell_content(s, 1, 1).unwrap();
        for way in ["tab", "name box", "undo"] {
            view.update(cx, |v, _| { v.show_sheet(0); v.x.drawing = Some(0); assert!(v.drawing_selected(), "{way}"); });
            cx.update(|window, app| window.draw(app).clear());
            match way {
                "tab" => { let tab = cx.debug_bounds("sheet-tab-1").unwrap(); cx.simulate_click(tab.center(), Modifiers::default()); }
                "name box" => cx.update(|window, app| view.update(app, |v, cx| { v.name_field.update(cx, |f, cx| f.set_text("Far", cx)); v.submit_name_box(window, cx) })),
                // The deletion undone was made on the other sheet.
                _ => view.update(cx, |v, cx| { v.undo(cx); }),
            }
            view.update(cx, |v, _| { assert_eq!((v.sheet(), v.x.drawing, v.drawing_selected()), (1, None, false), "{way}"); assert_eq!(cell(v, 1), "y", "{way}"); });
            cx.update(|window, app| { let f = view.read(app).field.focus_handle(app); window.focus(&f); window.draw(app).clear(); });
            cx.simulate_keystrokes("delete");
            view.update(cx, |v, cx| {
                assert_eq!((v.wb.x.drawings.len(), cell(v, 1), cell(v, 0)), (1, "".into(), "x".into()), "{way}");
                if way == "tab" { v.undo(cx); assert_eq!(cell(v, 1), "y"); }
            });
        }
        // An index left over from another sheet is no selection either.
        view.update(cx, |v, cx| { v.x.drawing = Some(0); assert!(!v.drawing_selected() && !v.shape_selected()); v.delete_drawing(cx); v.set_drawing_color(false, Some(1), cx); assert_eq!(v.wb.x.drawings[0].fill, Some(0x4472C4)); });
    }

    /// Backspace deletes the picked shape as Delete does, not the cells under it.
    #[gpui::test]
    fn backspace_deletes_the_picked_shape(cx: &mut TestAppContext) {
        let (view, cx) = view(cx);
        cx.update(|window, app| view.update(app, |v, cx| { v.wb.model.set_user_input(0, 1, 1, "x").unwrap(); window.focus(&v.field.focus_handle(cx)); v.insert_shape(ShapeKind::Rect, cx); }));
        cx.update(|window, app| window.draw(app).clear());
        cx.simulate_keystrokes("backspace");
        view.update(cx, |v, _| assert_eq!((v.wb.x.drawings.len(), v.wb.model.get_cell_content(0, 1, 1).unwrap()), (0, "x".into())));
    }

    #[gpui::test]
    fn double_click_edits_shape_text_and_pictures_insert(cx: &mut TestAppContext) {
        let (view, cx) = view(cx);
        cx.update(|window, app| view.update(app, |v, cx| { window.focus(&v.field.focus_handle(cx)); v.insert_shape(ShapeKind::TextBox, cx); }));
        cx.update(|window, app| window.draw(app).clear());
        let c = cx.debug_bounds("sheet-drawing-0").unwrap().center();
        cx.simulate_event(gpui::MouseDownEvent { button: MouseButton::Left, position: c, modifiers: Modifiers::default(), click_count: 2, first_mouse: false });
        cx.simulate_event(gpui::MouseUpEvent { button: MouseButton::Left, position: c, modifiers: Modifiers::default(), click_count: 2 });
        cx.update(|window, app| window.draw(app).clear());
        cx.simulate_input("你好");
        let ok = cx.debug_bounds("sheet-dialog-confirm").unwrap();
        cx.simulate_click(ok.center(), Modifiers::default());
        view.update(cx, |v, _| assert_eq!(v.wb.x.drawings[0].text, "你好"));
        let mut png = std::io::Cursor::new(vec![]);
        image::RgbaImage::new(40, 20).write_to(&mut png, image::ImageFormat::Png).unwrap();
        view.update(cx, |v, cx| { v.insert_picture(png.into_inner(), "png", cx); let r = v.wb.drawing_rect(&v.wb.x.drawings[1]).unwrap(); assert_eq!((r.width, r.height), (40., 20.)); v.insert_picture(b"nope".to_vec(), "png", cx); assert_eq!(v.wb.x.drawings.len(), 2); });
        cx.update(|window, app| window.draw(app).clear());
        assert!(cx.debug_bounds("sheet-drawing-1").is_some());
    }
}
