//! 格式刷: copies the selected shape's look (fill, outline, shadow) and text
//! format — or, while editing text, the caret's character and paragraph
//! format — onto the shapes or text clicked next. One click on the button
//! paints once; a double click (two presses in a row) keeps painting until
//! the button or Esc turns it off.

use super::SlidesView;
use gpui::*;
use pureoffice_slides::{Align, Gradient, Kind, Para, Rgb, ShadowSpec, Shape, rich};
use std::time::{Duration, Instant};

#[derive(Clone)]
pub(super) struct Look { fill: Option<Rgb>, grad: Option<Gradient>, line: Option<(Rgb, f32)>, shadow: Option<ShadowSpec> }

#[derive(Clone)]
pub(super) struct Painter {
    /// None when copied from text (only the text format paints).
    pub look: Option<Look>,
    pub run: Option<rich::RunLook>,
    pub para: Option<(Align, Option<f32>, Option<f32>, Option<f32>)>,
    pub sticky: bool,
    started: Instant,
}

fn paint_para(p: &mut Para, (align, line, before, after): (Align, Option<f32>, Option<f32>, Option<f32>)) { p.align = align;p.line_spacing = line;p.space_before = before;p.space_after = after; }

impl SlidesView {
    pub fn painter_on(&self) -> bool { self.ext.painter.is_some() }

    /// The 格式刷 button: copy the format (press twice quickly to keep it), or turn it off.
    pub fn toggle_painter(&mut self, cx: &mut Context<Self>) {
        if let Some(p) = &mut self.ext.painter {
            if !p.sticky && p.started.elapsed() < Duration::from_millis(600) { p.sticky = true; } else { self.ext.painter = None; }
            cx.notify();return;
        }
        let para = |p: &Para| (p.align, p.line_spacing, p.space_before, p.space_after);
        let painter = if self.rich.is_some() {
            Painter { look: None, run: self.rich_look(), para: self.rich_para_list().and_then(|p| p.first().map(para)), sticky: false, started: Instant::now() }
        } else {
            let Some(s) = self.selected.and_then(|i| self.active_shape(i)) else { return };
            if s.kind != Kind::Shape { self.note = Some(crate::settings::tr("格式刷可复制形状和文字的格式", "The format painter copies shape and text formats").into()); cx.notify(); return; }
            let first = s.text.as_ref().and_then(|t| t.paras.iter().find_map(|p| p.runs.iter().find(|r| r.text != "\n").map(|r| (rich::look(t, p, r), para(p)))));
            Painter { look: Some(Look { fill: s.fill, grad: s.fill_grad.clone(), line: s.line, shadow: s.shadow }), para: first.as_ref().map(|f| f.1), run: first.map(|f| f.0), sticky: false, started: Instant::now() }
        };
        self.ext.painter = Some(painter);
        cx.notify();
    }

    pub(super) fn painter_done(&mut self) { if self.ext.painter.as_ref().is_some_and(|p| !p.sticky) { self.ext.painter = None; } }

    /// Paints shape `i` of the active list (a click on the canvas).
    pub(super) fn paint_shape(&mut self, i: usize, cx: &mut Context<Self>) -> bool {
        let Some(p) = self.ext.painter.clone() else { return false };
        if self.active_shape(i).is_none_or(|s| s.kind != Kind::Shape) { return false; }
        self.checkpoint();
        if let Some(s) = self.active_shape_mut(i) {
            apply(s, &p);
        }
        self.selected = Some(i);self.extra_sel.clear();
        self.painter_done();
        self.changed(cx);
        true
    }

    /// Paints the text selected in the edited box (on mouse up).
    pub(super) fn paint_selection(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(p) = self.ext.painter.clone() else { return false };
        let Some(s) = self.rich.as_ref() else { return false };
        if s.sel.is_empty() { return false; }
        if let Some(run) = &p.run { self.rich_paint(run, cx); }
        if let Some(para) = p.para { self.rich_paras(move |q| paint_para(q, para), cx); }
        self.painter_done();
        cx.notify();
        true
    }
}

fn apply(s: &mut Shape, p: &Painter) {
    if let Some(l) = &p.look {
        s.fill = l.fill;s.fill_grad = l.grad.clone();s.line = l.line;
        if s.shadow != l.shadow { s.shadow = l.shadow;s.shadow_changed = true; }
        s.restyled = true;
    }
    if let Some(t) = &mut s.text {
        if let Some(run) = &p.run { let n = rich::flat(t).len(); rich::paint(t, 0..n, run); }
        if let Some(para) = p.para { for q in &mut t.paras { paint_para(q, para); } }
    }
    s.dirty = true;
}

#[cfg(test)]
mod tests {
    use super::super::SlidesView;
    use gpui::{Modifiers, TestAppContext, VisualTestContext, point, px};
    use pureoffice_slides::{EMU_PER_PT, Para, Presentation, Run, Shape, TextBody};

    fn deck() -> Presentation {
        let mut p = Presentation::new();p.slides[0].shapes.clear();
        let body = |t: &str, bold: bool, size: f32| TextBody { scale: 1., paras: vec![Para { def_size: 18., runs: vec![Run { text: t.into(), bold, size: Some(size), ..Default::default() }], ..Default::default() }], ..Default::default() };
        let mut a = Shape::new(1, "Source", "rect", (500_000, 500_000, 2_000_000, 800_000));a.fill = Some(0xC00000);a.line = Some((0x00B050, 3.));a.text = Some(body("source", true, 32.));
        let mut b = Shape::new(2, "Target", "rect", (500_000, 2_500_000, 2_000_000, 800_000));b.text = Some(body("target words", false, 14.));
        let mut c = Shape::new(3, "Third", "rect", (3_500_000, 2_500_000, 2_000_000, 800_000));c.text = Some(body("third", false, 14.));
        p.slides[0].shapes = vec![a, b, c];p.slides[0].dirty = true;
        p
    }
    fn draw(cx: &mut VisualTestContext) { cx.update(|window, app| window.draw(app).clear()); }
    /// Window position of a shape's centre (the canvas is the slide's own element).
    fn at(cx: &mut VisualTestContext, view: &gpui::Entity<SlidesView>, i: usize) -> gpui::Point<gpui::Pixels> {
        let edit = cx.debug_bounds("slide-canvas").expect("canvas");
        view.update(cx, |v, _| { let s = &v.pres.slides[0].shapes[i]; let k = v.scale; point(edit.origin.x + px((s.x + s.w / 2) as f32 * k), edit.origin.y + px((s.y + s.h / 2) as f32 * k)) })
    }

    #[gpui::test]
    fn painting_copies_shape_and_text_format_once_or_until_escape(cx: &mut TestAppContext) {
        cx.update(crate::input::bind_keys);
        let (view, cx) = cx.add_window_view(|window, cx| SlidesView::build(deck(), None, "Paint".into(), window, cx));
        cx.simulate_resize(gpui::size(px(1400.), px(900.)));
        draw(cx);
        view.update(cx, |v, cx| { v.selected = Some(0); v.toggle_painter(cx); assert!(v.painter_on()); });
        let b = at(cx, &view, 1);
        cx.simulate_click(b, Modifiers::default());
        draw(cx);
        view.update(cx, |v, cx| {
            let t = &v.pres.slides[0].shapes[1];
            assert_eq!((t.fill, t.line), (Some(0xC00000), Some((0x00B050, 3.))));
            let r = &t.text.as_ref().unwrap().paras[0].runs[0];
            assert_eq!((r.text.as_str(), r.bold, r.size), ("target words", true, Some(32.)), "text keeps its words, takes the format");
            assert!(!v.painter_on(), "one click paints once");
            v.undo(cx);
            assert_eq!(v.pres.slides[0].shapes[1].fill, None, "one undo step");
        });
        // Twice in a row: it stays on until Esc.
        view.update(cx, |v, cx| { v.selected = Some(0); v.toggle_painter(cx); v.toggle_painter(cx); });
        let (b, c) = (at(cx, &view, 1), at(cx, &view, 2));
        cx.simulate_click(b, Modifiers::default());
        draw(cx);
        cx.simulate_click(c, Modifiers::default());
        view.update(cx, |v, _| { assert!(v.painter_on()); assert_eq!(v.pres.slides[0].shapes[2].fill, Some(0xC00000)); });
        cx.simulate_keystrokes("escape");
        view.update(cx, |v, _| assert!(!v.painter_on()));
        let _ = EMU_PER_PT;
    }

    /// A title's 44 pt comes from its layout, the body's 18 pt from its own.
    #[gpui::test]
    fn inherited_sizes_and_colours_paint_too(cx: &mut TestAppContext) {
        cx.update(crate::input::bind_keys);
        let mut p = deck();
        for (s, size, color, font) in [(0, 44., 0x1F3864, "Heading"), (1, 18., 0, "Body"), (2, 18., 0, "Body")] {
            let t = p.slides[0].shapes[s].text.as_mut().unwrap();
            t.color = color;t.font = pureoffice_slides::Hint(font.into());t.paras[0].def_size = size;t.paras[0].runs[0].size = None;
        }
        let (view, cx) = cx.add_window_view(|window, cx| SlidesView::build(p, None, "Paint".into(), window, cx));
        cx.simulate_resize(gpui::size(px(1400.), px(900.)));
        draw(cx);
        let look = |v: &SlidesView, s: usize| v.pres.slides[0].shapes[s].text.as_ref().unwrap().paras[0].runs.iter().map(|r| (r.text.clone(), r.size, r.color, r.font.clone())).collect::<Vec<_>>();
        let title = |t: &str| (t.to_string(), Some(44.), Some(0x1F3864), Some("Heading".to_string()));
        // The selected shape's.
        view.update(cx, |v, cx| { v.selected = Some(0); v.toggle_painter(cx); assert!(v.paint_shape(1, cx)); assert_eq!(look(v, 1), [title("target words")]); });
        // The edited text's, onto part of another box.
        view.update_in(cx, |v, w, cx| { v.selected = Some(0); v.begin_edit(w, cx); });
        cx.run_until_parked();
        view.update(cx, |v, cx| v.toggle_painter(cx));
        view.update_in(cx, |v, w, cx| { v.end_edit(w, cx); v.selected = Some(2); v.begin_edit(w, cx); });
        cx.run_until_parked();
        view.update(cx, |v, cx| {
            v.rich.as_mut().unwrap().sel = 0..2;
            assert!(v.paint_selection(cx));
            assert_eq!(look(v, 2), [title("th"), ("ird".into(), None, None, None)]);
        });
    }

    #[gpui::test]
    fn text_format_paints_onto_selected_words(cx: &mut TestAppContext) {
        cx.update(crate::input::bind_keys);
        let (view, cx) = cx.add_window_view(|window, cx| SlidesView::build(deck(), None, "Paint".into(), window, cx));
        cx.simulate_resize(gpui::size(px(1400.), px(900.)));
        draw(cx);
        // Copy from text being edited: bold 32.
        view.update_in(cx, |v, w, cx| { v.selected = Some(0); v.begin_edit(w, cx); });
        cx.run_until_parked();
        view.update(cx, |v, cx| { v.toggle_painter(cx); assert!(v.ext.painter.as_ref().unwrap().look.is_none()); });
        // Edit the target and select "words": painting applies on release.
        view.update_in(cx, |v, w, cx| { v.end_edit(w, cx); v.selected = Some(1); v.begin_edit(w, cx); });
        cx.run_until_parked();
        view.update(cx, |v, cx| { v.rich.as_mut().unwrap().sel = 7..12; assert!(v.paint_selection(cx)); });
        view.update(cx, |v, _| {
            let runs = &v.pres.slides[0].shapes[1].text.as_ref().unwrap().paras[0].runs;
            assert_eq!(runs.iter().map(|r| (r.text.as_str(), r.bold)).collect::<Vec<_>>(), [("target ", false), ("words", true)]);
            assert_eq!(v.pres.slides[0].shapes[1].fill, None, "text painting leaves the shape alone");
            assert!(!v.painter_on());
        });
    }
}
