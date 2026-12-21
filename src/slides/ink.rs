//! 放映 tools: 激光笔 and 画笔 over the playing slide. Ink lives only for the
//! slide being shown and is never written to the file.

use super::SlidesView;
use gpui::{prelude::FluentBuilder, *};

#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub(super) enum Tool { #[default] Arrow, Laser, Pen }

#[derive(Default)]
pub(super) struct Ink {
    pub tool: Tool,
    /// Pointer in slide fractions (0..1) while 激光笔 is on.
    pub laser: Option<(f32, f32)>,
    pub strokes: Vec<Vec<(f32, f32)>>,
    pub drawing: bool,
    /// The slide the strokes belong to; a new slide starts clean.
    pub slide: Option<usize>,
}

/// `pos` (window) as fractions of the slide fitted into `vp`, if inside it.
pub(super) fn to_slide(pos: Point<Pixels>, vp: Size<Pixels>, size: (i64, i64)) -> Option<(f32, f32)> {
    let (sw, sh) = (size.0 as f32, size.1 as f32);
    let s = (f32::from(vp.width) / sw).min(f32::from(vp.height) / sh);
    if !(s.is_finite() && s > 0.) { return None; }
    let x = (f32::from(pos.x) - (f32::from(vp.width) - sw * s) / 2.) / (sw * s);
    let y = (f32::from(pos.y) - (f32::from(vp.height) - sh * s) / 2.) / (sh * s);
    ((0. ..=1.).contains(&x) && (0. ..=1.).contains(&y)).then_some((x, y))
}

impl SlidesView {
    pub(super) fn set_show_tool(&mut self, tool: Tool, cx: &mut Context<Self>) {
        self.ink.tool = if self.ink.tool == tool { Tool::Arrow } else { tool };
        self.ink.laser = None;
        self.ink.drawing = false;
        cx.notify();
    }

    pub(super) fn clear_ink(&mut self, cx: &mut Context<Self>) { self.ink.strokes.clear(); cx.notify(); }

    /// Keys while 放映: ⌘/Ctrl-L 激光笔, ⌘/Ctrl-P 画笔, E clears ink; Escape
    /// leaves a tool before it ends the show.
    pub(super) fn ink_key(&mut self, key: &str, cmd: bool, cx: &mut Context<Self>) -> bool {
        match (key, cmd) {
            ("l", true) => self.set_show_tool(Tool::Laser, cx),
            ("p", true) => self.set_show_tool(Tool::Pen, cx),
            ("a", true) => self.set_show_tool(Tool::Arrow, cx),
            ("e", false) if !self.ink.strokes.is_empty() => self.clear_ink(cx),
            ("escape", false) if self.ink.tool != Tool::Arrow => self.set_show_tool(Tool::Arrow, cx),
            _ => return false,
        }
        true
    }

    /// Pen down starts a stroke instead of advancing; true when taken.
    pub(super) fn ink_down(&mut self, pos: Point<Pixels>, vp: Size<Pixels>, cx: &mut Context<Self>) -> bool {
        if self.ink.tool != Tool::Pen { return false; }
        if let Some(p) = to_slide(pos, vp, self.pres.size) { self.ink.strokes.push(vec![p]); self.ink.drawing = true; cx.notify(); }
        true
    }

    pub(super) fn ink_move(&mut self, pos: Point<Pixels>, vp: Size<Pixels>, cx: &mut Context<Self>) {
        let p = to_slide(pos, vp, self.pres.size);
        match self.ink.tool {
            Tool::Laser => { self.ink.laser = p; cx.notify(); }
            Tool::Pen if self.ink.drawing => if let (Some(p), Some(s)) = (p, self.ink.strokes.last_mut()) { s.push(p); cx.notify(); },
            _ => {}
        }
    }

    pub(super) fn ink_up(&mut self) { self.ink.drawing = false; }

    /// Strokes and the laser dot over a slide of `w`×`h` pixels.
    pub(super) fn ink_overlay(&mut self, i: usize, w: f32, h: f32) -> AnyElement {
        if self.ink.slide != Some(i) { self.ink.strokes.clear(); self.ink.slide = Some(i); self.ink.drawing = false; }
        let strokes = self.ink.strokes.clone();
        let laser = self.ink.laser.filter(|_| self.ink.tool == Tool::Laser);
        canvas(|_, _, _| {}, move |b, _, window, _| {
            let at = |(x, y): (f32, f32)| point(b.origin.x + px(x * w), b.origin.y + px(y * h));
            for s in &strokes {
                if s.len() < 2 {
                    if let Some(&p) = s.first() { let c = at(p); let r = px(2.); window.paint_quad(fill(Bounds::new(point(c.x - r, c.y - r), size(r * 2., r * 2.)), rgb(0xE81123)).corner_radii(r)); }
                    continue;
                }
                let mut path = PathBuilder::stroke(px(3.));
                path.move_to(at(s[0]));
                for &p in &s[1..] { path.line_to(at(p)); }
                if let Ok(path) = path.build() { window.paint_path(path, rgb(0xE81123)); }
            }
            if let Some(p) = laser {
                let c = at(p);
                for (r, a) in [(px(11.), 0.25), (px(6.), 1.)] {
                    window.paint_quad(fill(Bounds::new(point(c.x - r, c.y - r), size(r * 2., r * 2.)), hsla(0., 1., 0.5, a)).corner_radii(r));
                }
            }
        }).absolute().left_0().top_0().w(px(w)).h(px(h)).into_any_element()
    }

    /// The small tool strip in a corner of 放映.
    pub(super) fn show_toolbar(&self, cx: &mut Context<Self>) -> AnyElement {
        let tr = crate::settings::tr;
        let button = |id: &'static str, label: &'static str, on: bool| div().id(id).px(px(10.)).py(px(4.)).rounded(px(4.)).text_size(px(12.)).cursor_pointer()
            .text_color(if on { gpui::white() } else { rgb(0xBBBBBB).into() }).when(on, |d| d.bg(rgb(0xE81123))).hover(|s| s.bg(rgba(0xffffff22))).child(label);
        let t = self.ink.tool;
        div().absolute().left(px(16.)).bottom(px(16.)).flex().gap(px(4.)).p(px(4.)).rounded(px(6.)).bg(rgba(0x000000aa)).opacity(0.85)
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(button("show-tool-arrow", tr("箭头", "Arrow"), t == Tool::Arrow).on_click(cx.listener(|v, _, _, cx| v.set_show_tool(Tool::Arrow, cx))))
            .child(button("show-tool-laser", tr("激光笔", "Laser"), t == Tool::Laser).on_click(cx.listener(|v, _, _, cx| v.set_show_tool(Tool::Laser, cx))))
            .child(button("show-tool-pen", tr("画笔", "Pen"), t == Tool::Pen).on_click(cx.listener(|v, _, _, cx| v.set_show_tool(Tool::Pen, cx))))
            .when(!self.ink.strokes.is_empty(), |d| d.child(button("show-tool-clear", tr("清除墨迹", "Erase ink"), false).on_click(cx.listener(|v, _, _, cx| v.clear_ink(cx)))))
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::{to_slide, Tool};
    use gpui::{point, px, size, AppContext};

    /// Stands in for the office window, which handles 打印 above the view.
    struct Host { slides: gpui::Entity<super::SlidesView>, printed: bool }
    impl gpui::Render for Host {
        fn render(&mut self, _: &mut gpui::Window, cx: &mut gpui::Context<Self>) -> impl gpui::IntoElement {
            use gpui::{InteractiveElement, ParentElement, Styled};
            gpui::div().size_full().on_action(cx.listener(|h, _: &crate::office::PrintDoc, _, _| h.printed = true)).child(self.slides.clone())
        }
    }

    #[gpui::test]
    fn print_shortcut_picks_the_pen_during_a_show(cx: &mut gpui::TestAppContext) {
        // ⌘P is 打印 in the window keymap; bindings run before key listeners.
        cx.update(|cx| cx.bind_keys([gpui::KeyBinding::new("cmd-p", crate::office::PrintDoc, None)]));
        let (host, cx) = cx.add_window_view(|window, cx| Host { slides: cx.new(|cx| super::SlidesView::build(pureoffice_slides::Presentation::new(), None, "Ink".into(), window, cx)), printed: false });
        let view = host.update(cx, |h, _| h.slides.clone());
        view.update_in(cx, |v, window, cx| v.start_show(0, window, cx));
        cx.run_until_parked();
        cx.simulate_keystrokes("cmd-p");
        view.update(cx, |v, _| assert!(v.ink.tool == Tool::Pen));
        host.update(cx, |h, _| assert!(!h.printed, "the show keeps ⌘P"));
    }

    #[test]
    fn pointer_maps_into_the_letterboxed_slide() {
        // A 16:9 slide in a 1000×1000 window sits in a 562.5-pixel band.
        let vp = size(px(1000.), px(1000.));
        let s = (16_000, 9_000);
        assert_eq!(to_slide(point(px(500.), px(500.)), vp, s), Some((0.5, 0.5)));
        assert_eq!(to_slide(point(px(0.), px(218.75)), vp, s), Some((0., 0.)));
        assert_eq!(to_slide(point(px(500.), px(100.)), vp, s), None, "the black band is outside");
    }
}
