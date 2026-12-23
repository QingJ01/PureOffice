//! 标尺 (视图 › 标尺) and 制表位 (开始 › 段落 › 制表位…): the caret
//! paragraph's page margins, indents and tab stops over the page. Drag a
//! marker to change it, click the bar to add a stop of the kind picked in
//! the corner box, drag a stop off the bar to remove it.

use super::WriterView;
use super::dialogs::{FormSpec, FormValues, Row};
use super::shapes::{cm, px_of_cm};
use crate::model::{TabAlign, TabLeader, TabStop};
use crate::settings::tr;
use crate::theme::{self, Theme, craft};
use gpui::*;

pub const RULER_H: f32 = 22.;
const PX_PER_CM: f32 = 96. / 2.54;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Handle { MarginLeft, MarginRight, First, Left, Right, Tab(usize) }

/// A marker being dragged: where it is now (unzoomed px from the page's
/// left edge) and whether it left the bar (a stop dragged off is removed).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Drag { pub handle: Handle, pub x: f32, pub off: bool }

/// The caret paragraph's ruler, unzoomed px from the page's left edge.
#[derive(Clone, Debug, PartialEq)]
pub struct Geom { pub page_w: f32, pub left: f32, pub right: f32, pub indent: f32, pub first: f32, pub indent_right: f32, pub tabs: Vec<TabStop> }

impl Geom {
    /// The marker at `x` (`top`: the upper half, where 首行缩进 sits).
    pub fn hit(&self, x: f32, top: bool, tol: f32) -> Option<Handle> {
        let near = |v: f32| (v - x).abs() <= tol;
        if !top && let Some(i) = self.tabs.iter().position(|t| near(self.left + t.pos)) { return Some(Handle::Tab(i)); }
        if top && near(self.first) { return Some(Handle::First); }
        if !top && near(self.indent) { return Some(Handle::Left); }
        if !top && near(self.indent_right) { return Some(Handle::Right); }
        if near(self.left) { return Some(Handle::MarginLeft); }
        if near(self.right) { return Some(Handle::MarginRight); }
        None
    }
}

/// 0.1 cm steps.
fn snap(x: f32) -> f32 { (x / PX_PER_CM * 10.).round() / 10. * PX_PER_CM }

const ALIGN_GLYPH: [(TabAlign, &str); 4] = [(TabAlign::Left, "L"), (TabAlign::Center, "⊥"), (TabAlign::Right, "┘"), (TabAlign::Decimal, "⊥.")];

impl WriterView {
    pub fn toggle_ruler(&mut self, cx: &mut Context<Self>) {
        self.ruler_open = !self.ruler_open;
        cx.notify();
    }

    pub fn ruler_geom(&self) -> Geom {
        let page = self.caret_page();
        let (page_w, _) = page.size_px();
        let (left, right) = (page.margins.left, page_w - page.margins.right);
        let block = self.core.block(self.core.sel.head.block);
        let para = block.map(|b| b.para).unwrap_or_default();
        let indent = left + para.indent_left;
        Geom { page_w, left, right, indent, first: indent + para.indent_first, indent_right: right - para.indent_right, tabs: block.map(|b| b.ext().tabs).unwrap_or_default() }
    }

    /// The paragraph indents (None keeps a value).
    fn set_indents(&mut self, left: Option<f32>, first: Option<f32>, right: Option<f32>, cx: &mut Context<Self>) {
        let ids = self.para_targets();
        self.core.update_paragraph(&ids, move |p| {
            if let Some(v) = left { p.indent_left = v; }
            if let Some(v) = first { p.indent_first = v; }
            if let Some(v) = right { p.indent_right = v; }
        });
        if !self.show_track_error(cx) { self.core.dirty = false; self.changed(cx); }
    }

    /// Edit the 制表位 of the selected paragraphs.
    pub fn edit_tabs(&mut self, f: impl Fn(&mut Vec<TabStop>), cx: &mut Context<Self>) {
        let ids = self.para_targets();
        if self.core.update_para_ext(&ids, |e| f(&mut e.tabs)) { self.changed(cx); } else { self.show_track_error(cx); }
    }

    /// A finished drag.
    pub fn ruler_apply(&mut self, d: Drag, cx: &mut Context<Self>) {
        let g = self.ruler_geom();
        // Margins snap on the page, the rest from the left margin.
        let m = snap(d.x.clamp(0., g.page_w));
        let x = g.left + snap(d.x.clamp(0., g.page_w) - g.left);
        match d.handle {
            Handle::MarginLeft => { let v = m.min(g.right - 72.).max(0.); self.edit_pages(false, |s| s.margins.left = v, cx); }
            Handle::MarginRight => { let v = (g.page_w - m).min(g.page_w - g.left - 72.).max(0.); self.edit_pages(false, |s| s.margins.right = v, cx); }
            Handle::First => self.set_indents(None, Some((x - g.indent).max(0.)), None, cx),
            // The lower marker keeps the first line where it is.
            Handle::Left => { let left = (x - g.left).clamp(0., (g.indent_right - g.left - 24.).max(0.)); self.set_indents(Some(left), Some((g.first - g.left - left).max(0.)), None, cx); }
            Handle::Right => self.set_indents(None, None, Some(snap(g.right - d.x).clamp(0., (g.right - g.indent - 24.).max(0.))), cx),
            Handle::Tab(i) => {
                let Some(old) = g.tabs.get(i).copied() else { return };
                let pos = x - g.left;
                let off = d.off || pos <= 0. || x >= g.right;
                self.edit_tabs(move |tabs| {
                    let at = tabs.iter().position(|t| (t.pos - old.pos).abs() < 0.5);
                    match at { Some(j) if off => { tabs.remove(j); } Some(j) => tabs[j].pos = pos, None => {} }
                }, cx);
            }
        }
    }

    /// A click on the bar away from the markers: a new stop there.
    pub fn ruler_add_tab(&mut self, x: f32, cx: &mut Context<Self>) {
        let g = self.ruler_geom();
        let pos = snap(x - g.left);
        if pos <= 0. || x >= g.right { return; }
        let align = self.ruler_tab;
        self.edit_tabs(move |tabs| tabs.push(TabStop { pos, align, leader: TabLeader::None }), cx);
    }

    fn ruler_local(&self, p: Point<Pixels>) -> (f32, f32) {
        let b = self.ruler_bounds.get();
        let z = self.zoom_used.get().max(0.01);
        (f32::from(p.x - b.left()) / z, f32::from(p.y - b.top()))
    }

    fn ruler_down(&mut self, ev: &MouseDownEvent, cx: &mut Context<Self>) {
        cx.stop_propagation();
        let (x, y) = self.ruler_local(ev.position);
        let z = self.zoom_used.get().max(0.01);
        match self.ruler_geom().hit(x, y < RULER_H / 2., 5. / z) {
            Some(handle) => self.ruler_drag = Some(Drag { handle, x, off: false }),
            None => self.ruler_add_tab(x, cx),
        }
        cx.notify();
    }

    /// Root mouse move while a marker is held; true when consumed.
    pub(super) fn ruler_move(&mut self, ev: &MouseMoveEvent, cx: &mut Context<Self>) -> bool {
        let Some(mut d) = self.ruler_drag else { return false };
        let (x, y) = self.ruler_local(ev.position);
        d.x = x;
        d.off = !(-16. ..=RULER_H + 16.).contains(&y);
        self.ruler_drag = Some(d);
        cx.notify();
        true
    }

    /// Root mouse up: apply the held marker; true when consumed.
    pub(super) fn ruler_up(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(d) = self.ruler_drag.take() else { return false };
        self.ruler_apply(d, cx);
        cx.notify();
        true
    }

    /// The bar over the page area, lined up with the centred page.
    pub(super) fn ruler_el(&self, zoom: f32, cx: &mut Context<Self>) -> AnyElement {
        let g = self.ruler_geom();
        let drag = self.ruler_drag;
        let cell = self.ruler_bounds.clone();
        let max_w = self.pages.pages.iter().map(|p| p.setup.size_px().0).fold(self.page_setup().size_px().0, f32::max);
        let z = zoom;
        // Numbers every centimetre, counted from the left margin both ways.
        let mut labels = vec![];
        let mut n = -((g.left / PX_PER_CM).floor() as i32);
        while (g.left + n as f32 * PX_PER_CM) < g.page_w {
            let x = g.left + n as f32 * PX_PER_CM;
            if n != 0 && x > 4. { labels.push(div().absolute().top(px(5.)).left(px(x * z - 8.)).w(px(16.)).flex().justify_center().text_size(px(8.5)).line_height(px(10.)).text_color(Theme::text_caption()).child(n.abs().to_string())); }
            n += 1;
        }
        let paint_g = g.clone();
        let bar = div().id("writer-ruler").debug_selector(|| "writer-ruler".into()).relative().flex_none().w(px(g.page_w * z)).h(px(RULER_H)).cursor_default()
            .child(canvas(move |b, _, _| { cell.set(b); b }, move |_, b, window, _| {
                let g = &paint_g;
                let at = |x: f32| b.left() + px(x * z);
                window.paint_quad(fill(b, theme::c(craft::N300)));
                window.paint_quad(fill(Bounds::new(point(at(g.left), b.top() + px(3.)), size(px((g.right - g.left) * z), px(RULER_H - 6.))), Theme::window()));
                let ink = Theme::text_caption();
                let mut q = 0;
                loop {
                    let x = (g.left / (PX_PER_CM / 4.)).fract() * (PX_PER_CM / 4.) + q as f32 * PX_PER_CM / 4.;
                    if x > g.page_w { break; }
                    let quarter = (((x - g.left) / (PX_PER_CM / 4.)).round() as i32).rem_euclid(4);
                    let h = match quarter { 0 => 0., 2 => 5., _ => 3. };
                    if h > 0. { window.paint_quad(fill(Bounds::new(point(at(x), b.top() + px((RULER_H - h) / 2.)), size(px(1.), px(h))), ink)); }
                    q += 1;
                }
                let tri = |x: f32, down: bool| {
                    let (y0, y1) = if down { (0., 7.) } else { (RULER_H, RULER_H - 7.) };
                    let mut p = PathBuilder::fill();
                    p.move_to(point(at(x) - px(5.), b.top() + px(y0)));
                    p.line_to(point(at(x) + px(5.), b.top() + px(y0)));
                    p.line_to(point(at(x), b.top() + px(y1)));
                    p.close();
                    p.build().ok()
                };
                for path in [tri(g.first, true), tri(g.indent, false), tri(g.indent_right, false)].into_iter().flatten() { window.paint_path(path, theme::c(craft::N700)); }
                for t in &g.tabs {
                    let x = at(g.left + t.pos);
                    let y = b.top() + px(RULER_H - 9.);
                    window.paint_quad(fill(Bounds::new(point(x, y), size(px(1.5), px(6.))), Theme::text()));
                    let (l, r) = match t.align { TabAlign::Left => (px(0.), px(5.)), TabAlign::Right => (px(-5.), px(0.)), _ => (px(-4.), px(4.)) };
                    window.paint_quad(fill(Bounds::new(point(x + l, y + px(5.)), size(r - l + px(1.5), px(1.5))), Theme::text()));
                    if t.align == TabAlign::Decimal { window.paint_quad(fill(Bounds::new(point(x + px(3.), y + px(1.)), size(px(1.5), px(1.5))), Theme::text())); }
                }
                if let Some(d) = drag.filter(|d| !d.off) { window.paint_quad(fill(Bounds::new(point(at(d.x), b.top()), size(px(1.), px(RULER_H))), Theme::caret())); }
            }).absolute().inset_0())
            .children(labels)
            .on_mouse_down(MouseButton::Left, cx.listener(|v, ev: &MouseDownEvent, _, cx| v.ruler_down(ev, cx)));
        let glyph = ALIGN_GLYPH.iter().find(|(a, _)| *a == self.ruler_tab).map_or("L", |(_, g)| *g);
        let kind = div().id("ruler-tab-kind").absolute().left(px(6.)).top(px(2.)).size(px(RULER_H - 2.)).flex().items_center().justify_center().rounded(px(3.)).border_1().border_color(Theme::line_border()).bg(Theme::window()).text_size(px(11.)).text_color(Theme::text()).cursor_pointer()
            .child(glyph)
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(|v, _, _, cx| { let i = ALIGN_GLYPH.iter().position(|(a, _)| *a == v.ruler_tab).unwrap_or(0); v.ruler_tab = ALIGN_GLYPH[(i + 1) % 4].0; cx.notify(); }));
        let scroll_x = self.scroll.offset().x;
        div().relative().flex_none().w_full().h(px(RULER_H + 4.)).pt(px(2.)).overflow_hidden().bg(super::render::desk()).border_b_1().border_color(Theme::line_border())
            .child(div().relative().left(scroll_x).w_full().min_w(px(max_w * z + 2. * super::render::SHEET_PAD)).flex().justify_center().child(bar))
            .child(kind)
            .into_any_element()
    }

    /// 制表位… dialog: the stops of the caret paragraph.
    pub fn open_tabs_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let tabs = self.ruler_geom().tabs;
        let items: Vec<String> = tabs.iter().map(|t| {
            let a = TabAlign::ALL.iter().find(|(x, ..)| *x == t.align).map_or("", |(_, zh, en)| tr(zh, en));
            let l = TabLeader::ALL.iter().find(|(x, ..)| *x == t.leader).map_or("", |(_, zh, en)| tr(zh, en));
            format!("{} {}  {a}  {l}", cm(t.pos), tr("厘米", "cm"))
        }).collect();
        let aligns: Vec<(&str, &str)> = TabAlign::ALL.iter().map(|(_, zh, en)| (*zh, *en)).collect();
        let leaders: Vec<(&str, &str)> = TabLeader::ALL.iter().map(|(_, zh, en)| (*zh, *en)).collect();
        let first = tabs.first().copied();
        let rows = vec![
            Row::list("stops", "制表位", "Tab stops", items, first.map(|_| 0)),
            Row::field("pos", "位置（厘米）", "Position (cm)", first.map(|t| cm(t.pos)).unwrap_or_default()),
            Row::choice("align", "对齐方式", "Alignment", &aligns, first.and_then(|t| TabAlign::ALL.iter().position(|(a, ..)| *a == t.align)).unwrap_or(0)),
            Row::choice("leader", "前导符", "Leader", &leaders, first.and_then(|t| TabLeader::ALL.iter().position(|(l, ..)| *l == t.leader)).unwrap_or(0)),
            Row::note("位置从左页边距算起；按 Tab 键时，文字对齐到下一个制表位（没有时每 0.74 厘米一个默认位置）。", "Positions count from the left margin; Tab moves text to the next stop (every 0.74 cm when none is set)."),
        ];
        let spec = FormSpec::new("dlg-tabs", "制表位", "Tabs", rows).width(440.)
            .button("set", "设置", "Set").button("clear", "清除", "Clear").button("clear-all", "全部清除", "Clear all")
            .validate(|v| {
                if v.action == Some("clear") || v.action == Some("clear-all") || v.text("pos").trim().is_empty() { return Ok(()); }
                match v.num("pos") { Some(p) if p > 0. && p < 100. => Ok(()), _ => Err(tr("请输入有效的位置", "Enter a valid position")) }
            });
        self.dialogs.update(cx, |d, cx| d.open_form(spec, window, cx));
    }

    pub(super) fn apply_tabs_form(&mut self, v: &FormValues, window: &mut Window, cx: &mut Context<Self>) {
        let tabs = self.ruler_geom().tabs;
        match v.action {
            Some("clear-all") => self.edit_tabs(|t| t.clear(), cx),
            Some("clear") => { if let Some(old) = v.list("stops").and_then(|i| tabs.get(i).copied()) { self.edit_tabs(move |t| t.retain(|s| (s.pos - old.pos).abs() >= 0.5), cx); } }
            _ => if let Some(pos) = v.num("pos").filter(|_| !v.text("pos").trim().is_empty()) {
                let stop = TabStop { pos: snap(px_of_cm(pos)), align: TabAlign::ALL[v.choice("align").min(3)].0, leader: TabLeader::ALL[v.choice("leader").min(4)].0 };
                self.edit_tabs(move |t| { t.retain(|s| (s.pos - stop.pos).abs() >= 0.5); t.push(stop); }, cx);
            },
        }
        // 设置 / 清除 keep the dialog open, as in Word.
        if v.action.is_some() { self.open_tabs_dialog(window, cx); }
    }
}

#[cfg(test)]
mod tests {
    use super::{Drag, Handle, PX_PER_CM, WriterView};
    use crate::model::{Block, Document, TabAlign, TabLeader};
    use gpui::{Context, Modifiers, TestAppContext, VisualTestContext, Window, point, px};

    #[gpui::test]
    fn ruler_drags_indents_margins_and_tab_stops(cx: &mut TestAppContext) {
        let (view, cx) = cx.add_window_view(|window, cx| WriterView::build(Document { blocks: vec![Block::text("目录\t1"), Block::text("第二段")], ..Default::default() }, None, Default::default(), window, cx));
        view.update_in(cx, |v, window, cx| { v.toggle_ruler(cx); run(v, window, cx) });
        // A real drag on the painted bar: the first-line marker 1 cm right.
        draw(cx);
        let bar = cx.debug_bounds("writer-ruler").expect("ruler painted");
        let (g, z) = view.update(cx, |v, _| (v.ruler_geom(), v.zoom_used.get()));
        let from = point(bar.left() + px(g.first * z), bar.top() + px(3.));
        cx.simulate_mouse_down(from, gpui::MouseButton::Left, Modifiers::default());
        cx.simulate_mouse_move(from + point(px(PX_PER_CM * z), px(0.)), Some(gpui::MouseButton::Left), Modifiers::default());
        cx.simulate_mouse_up(from + point(px(PX_PER_CM * z), px(0.)), gpui::MouseButton::Left, Modifiers::default());
        let first = view.update(cx, |v, _| v.core.doc.blocks[0].para.indent_first);
        assert!((first - PX_PER_CM).abs() < 0.5, "{first}");
        // A click on the empty bar adds a stop of the corner box's kind.
        let at = point(bar.left() + px((g.left + 4. * PX_PER_CM) * z), bar.top() + px(18.));
        cx.simulate_mouse_down(at, gpui::MouseButton::Left, Modifiers::default());
        cx.simulate_mouse_up(at, gpui::MouseButton::Left, Modifiers::default());
        view.update(cx, |v, _| { let t = &v.core.doc.blocks[0].ext().tabs; assert_eq!(t.len(), 2); assert!(t.iter().any(|t| (t.pos - 4. * PX_PER_CM).abs() < 0.5 && t.align == TabAlign::Left)); });
        draw(cx);
    }

    fn draw(cx: &mut VisualTestContext) { for _ in 0..2 { cx.update(|window, app| { let _ = window.render_offscreen(app); }); } }

    fn run(v: &mut WriterView, window: &mut Window, cx: &mut Context<WriterView>) {
        let a = v.core.doc.blocks[0].id;
        v.core.sel = crate::editor::core::Selection::caret(crate::editor::core::Pos::new(a, 0));
        // 制表位 dialog: a right stop with dot leaders at 12 cm.
        v.open_tabs_dialog(window, cx);
        v.dialogs.update(cx, |d, cx| { d.set_form_text("pos", "12", cx); d.set_form_pick("align", 2, cx); d.set_form_pick("leader", 1, cx); });
        let mut values = v.dialogs.read(cx).form_values(cx).unwrap();
        values.action = Some("set");
        v.apply_form(&values, window, cx);
        // 设置 keeps the dialog open, as in Word.
        assert!(v.dialogs.read(cx).form_values(cx).is_some());
        v.dialogs.update(cx, |d, cx| d.cancel(window, cx));
        let t = v.core.doc.blocks[0].ext().tabs;
        assert_eq!(t.len(), 1);
        assert_eq!((t[0].align, t[0].leader), (TabAlign::Right, TabLeader::Dot));
        assert!((t[0].pos - 12. * PX_PER_CM).abs() < 0.5);
        // Pages lay "目录<tab>1" out with the 1 ending at the stop.
        v.repaginate(window);
        // The model edits behind the markers.
        let g = v.ruler_geom();
        v.ruler_apply(Drag { handle: Handle::Right, x: g.right - PX_PER_CM, off: false }, cx);
        assert!((v.core.doc.blocks[0].para.indent_right - PX_PER_CM).abs() < 0.5);
        v.ruler_apply(Drag { handle: Handle::Left, x: g.left + 2. * PX_PER_CM, off: false }, cx);
        assert!((v.core.doc.blocks[0].para.indent_left - 2. * PX_PER_CM).abs() < 0.5);
        let margin = v.caret_page().margins.left;
        v.ruler_apply(Drag { handle: Handle::MarginLeft, x: margin + PX_PER_CM, off: false }, cx);
        assert!((v.caret_page().margins.left - margin - PX_PER_CM).abs() < 2., "margins snap to 0.1 cm");
        v.ruler_apply(Drag { handle: Handle::Tab(0), x: 0., off: true }, cx);
        assert!(v.core.doc.blocks[0].ext().tabs.is_empty());
        // Back to the first stop for the painted check; Tab types a tab.
        v.ruler_add_tab(v.ruler_geom().left + 10. * PX_PER_CM, cx);
        v.core.sel = crate::editor::core::Selection::caret(crate::editor::core::Pos::new(a, "目录".len()));
        v.tab_key(false, cx);
        assert_eq!(v.core.doc.blocks[0].text.text, "目录\t\t1");
        let ids: Vec<_> = super::super::ribbon::ribbon().commands().iter().map(|c| c.id).collect();
        for id in ["rb-tabs", "rb-vw-ruler"] { assert!(ids.contains(&id), "{id}"); }
        v.core.undo();
        v.ruler_apply(Drag { handle: Handle::Left, x: g.left, off: false }, cx);
        v.ruler_apply(Drag { handle: Handle::Right, x: g.right, off: false }, cx);
        v.core.update_paragraph(&[a], |p| p.indent_first = 0.);
    }
}
