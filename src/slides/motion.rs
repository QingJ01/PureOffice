//! 动画 › 动作路径: drawing a custom path on the slide, and the path of the
//! selected motion animation drawn over the canvas (green start, red end).

use super::SlidesView;
use gpui::*;
use pureoffice_slides::animation::{Animation, Effect};

/// A custom path being drawn: the shape's centre and the clicked points (EMU).
pub(super) struct PathDraw { shape: u32, centre: (i64, i64), points: Vec<(i64, i64)>, replace: bool }

fn tr(zh: &'static str, en: &'static str) -> &'static str { crate::settings::tr(zh, en) }

impl SlidesView {
    pub fn drawing_path(&self) -> bool { self.ext.path_draw.is_some() }

    /// 自定义路径: click points from the selected shape's centre; double-click or Enter ends it.
    /// With `replace`, the selected animation becomes the drawn path.
    pub fn start_path_draw(&mut self, replace: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.end_edit(window, cx);if self.editing || !self.animation_editable() { return; }
        let Some(s) = self.selected.and_then(|i| self.active_shape(i)) else { return };
        self.ext.path_draw = Some(PathDraw { shape: s.id, centre: (s.x + s.w / 2, s.y + s.h / 2), points: vec![], replace: replace && self.animation_index().is_some() });
        self.note = Some(tr("单击添加路径点，双击或按回车完成，Esc 取消", "Click to add points; double-click or Enter to finish, Esc to cancel").into());
        window.focus(&self.focus);cx.notify();
    }

    pub(super) fn cancel_path_draw(&mut self, cx: &mut Context<Self>) { self.ext.path_draw = None; self.note = None; cx.notify(); }

    /// A click while drawing (slide EMU).
    pub(super) fn path_click(&mut self, at: (i64, i64), clicks: usize, cx: &mut Context<Self>) {
        let Some(d) = &mut self.ext.path_draw else { return };
        if d.points.last() != Some(&at) { d.points.push(at); }
        if clicks >= 2 { self.finish_path_draw(cx); } else { cx.notify(); }
    }

    pub(super) fn finish_path_draw(&mut self, cx: &mut Context<Self>) {
        let Some(d) = self.ext.path_draw.take() else { return };
        self.note = None;
        if d.points.is_empty() { cx.notify(); return; }
        let (w, h) = (self.pres.size.0.max(1) as f32, self.pres.size.1.max(1) as f32);
        let mut path = vec![(0., 0.)];
        path.extend(d.points.iter().map(|&(x, y)| (((x - d.centre.0) as f32 / w * 1e4).round() / 1e4, ((y - d.centre.1) as f32 / h * 1e4).round() / 1e4)));
        if d.replace { self.change_animation(move |a| { *a = Animation { path, curve: false, preset: 0, ..Animation::new(a.shape, Effect::Path, false) }.with_timing(a); }, cx); }
        else { let mut a = Animation::new(d.shape, Effect::Path, false);a.path = path;a.preset = 0;self.push_animation(a, cx); }
    }

    /// 反转路径方向.
    pub fn reverse_path(&mut self, cx: &mut Context<Self>) {
        self.change_animation(|a| if a.effect == Effect::Path {
            let end = *a.path.last().unwrap_or(&(0., 0.));
            a.path = a.path.iter().rev().map(|(x, y)| (x - end.0, y - end.1)).collect();a.preset = 0;
        }, cx);
    }

    /// The draft path, or the selected motion path, over the canvas (slide px).
    pub(super) fn path_overlay(&self) -> Option<AnyElement> {
        let k = self.scale;let (sw, sh) = (self.pres.size.0 as f32 * k, self.pres.size.1 as f32 * k);
        let (pts, draft): (Vec<(f32, f32)>, bool) = if let Some(d) = &self.ext.path_draw {
            (std::iter::once(d.centre).chain(d.points.iter().copied()).map(|(x, y)| (x as f32 * k, y as f32 * k)).collect(), true)
        } else {
            if !self.animation.pane { return None; }
            let i = self.animation_index()?;let slide = self.pres.slides.get(self.current)?;let a = slide.animations.effects.get(i)?;
            if a.effect != Effect::Path { return None; }
            let s = self.active_shapes().iter().find(|s| s.id == a.shape)?;
            let (cx0, cy0) = ((s.x + s.w / 2) as f32 * k, (s.y + s.h / 2) as f32 * k);
            ((0..=48).map(|i| { let (x, y) = a.path_at(i as f32 / 48.); (cx0 + x * sw, cy0 + y * sh) }).collect(), false)
        };
        if pts.is_empty() { return None; }
        Some(canvas(|_, _, _| {}, move |b, _, window, _| {
            let at = |(x, y): (f32, f32)| point(b.origin.x + px(x), b.origin.y + px(y));
            if pts.len() >= 2 {
                let mut p = PathBuilder::stroke(px(if draft { 2. } else { 1.5 }));p.move_to(at(pts[0]));
                for &q in &pts[1..] { p.line_to(at(q)); }
                if let Ok(p) = p.build() { window.paint_path(p, crate::theme::c(crate::theme::craft::N600)); }
            }
            for (q, color) in [(pts[0], crate::theme::craft::old::G500), (pts[pts.len() - 1], crate::theme::craft::R500)] {
                window.paint_quad(fill(Bounds::new(at((q.0 - 4., q.1 - 4.)), size(px(8.), px(8.))), crate::theme::c(color)).corner_radii(px(4.)));
            }
        }).absolute().top_0().left_0().size_full().into_any_element())
    }
}

trait WithTiming { fn with_timing(self, from: &Animation) -> Animation; }
impl WithTiming for Animation {
    /// Keeps the trigger and timing of the animation it replaces.
    fn with_timing(mut self, from: &Animation) -> Animation { self.trigger = from.trigger;self.duration_ms = from.duration_ms;self.delay_ms = from.delay_ms;self }
}

#[cfg(test)]
mod tests {
    use super::super::SlidesView;
    use gpui::{Modifiers, TestAppContext, VisualTestContext, point, px};
    use pureoffice_slides::{Presentation, Shape, animation::Effect};

    fn draw(cx: &mut VisualTestContext) { cx.update(|window, app| window.draw(app).clear()); }

    #[gpui::test]
    fn emphasis_effects_are_added_tuned_and_played(cx: &mut TestAppContext) {
        let mut p = Presentation::new();let mut s = Shape::new(7, "Box", "rect", (1_000_000, 1_000_000, 1_000_000, 1_000_000));s.fill = Some(0xFFFFFF);p.slides[0].shapes = vec![s];
        let (view, cx) = cx.add_window_view(|window, cx| SlidesView::build(p, None, "Emphasis".into(), window, cx));
        cx.simulate_resize(gpui::size(px(1400.), px(900.)));
        view.update_in(cx, |v, w, cx| {
            v.selected = Some(0);
            v.add_animation(Effect::Spin, false, w, cx);
            v.change_animation(|a| a.amount = 90., cx);
            v.add_animation(Effect::Color, false, w, cx);
            v.change_animation(|a| a.color = 0x0070C0, cx);
            v.add_motion(4, w, cx);
            v.set_animation_effect(Effect::Grow, false, cx);
            let a = &v.pres.slides[0].animations.effects;
            assert_eq!(a.iter().map(|a| a.effect).collect::<Vec<_>>(), [Effect::Spin, Effect::Color, Effect::Grow]);
            assert!(a[2].path.is_empty() && a[2].amount == 1.5, "switching to grow drops the path");
            // Played to the end: turned, recoloured, grown, and still there.
            v.show = Some(0);v.animation.build = 9;
            let f = v.pres.slides[0].animations.frame(7, 9, 0);
            assert!(f.visible && f.rot == 90. && f.tint == Some((0x0070C0, 1.)) && (f.scale - 1.5).abs() < 1e-4);
        });
        draw(cx);
        view.update(cx, |v, cx| { v.show = None; v.undo(cx); assert_eq!(v.pres.slides[0].animations.effects[2].effect, Effect::Path); });
    }

    #[gpui::test]
    fn drawing_a_custom_path_adds_a_motion_animation(cx: &mut TestAppContext) {
        cx.update(crate::input::bind_keys);
        let mut p = Presentation::new();p.slides[0].shapes = vec![Shape::new(7, "Ball", "ellipse", (1_000_000, 1_000_000, 1_000_000, 1_000_000))];
        let (view, cx) = cx.add_window_view(|window, cx| SlidesView::build(p, None, "Path".into(), window, cx));
        cx.simulate_resize(gpui::size(px(1400.), px(900.)));
        draw(cx);
        view.update_in(cx, |v, w, cx| { v.selected = Some(0); v.start_path_draw(false, w, cx); assert!(v.drawing_path()); });
        let edit = cx.debug_bounds("slide-canvas").expect("canvas");
        let k = view.update(cx, |v, _| v.scale);
        let at = |x: i64, y: i64| point(edit.origin.x + px(x as f32 * k), edit.origin.y + px(y as f32 * k));
        cx.simulate_click(at(3_000_000, 1_500_000), Modifiers::default());
        cx.simulate_click(at(3_000_000, 3_000_000), Modifiers::default());
        cx.simulate_keystrokes("enter");
        view.update(cx, |v, cx| {
            assert!(!v.drawing_path());
            let a = &v.pres.slides[0].animations.effects;
            assert_eq!(a.len(), 1);assert_eq!(a[0].effect, Effect::Path);assert_eq!(a[0].path.len(), 3);
            let (w, h) = (v.pres.size.0 as f32, v.pres.size.1 as f32);
            assert!((a[0].path[1].0 - 1_500_000. / w).abs() < 2e-3 && (a[0].path[2].1 - 1_500_000. / h).abs() < 2e-3, "{:?}", a[0].path);
            assert!(v.path_overlay().is_some(), "the selected path is drawn while the pane is open");
            v.reverse_path(cx);
            let r = &v.pres.slides[0].animations.effects[0].path;assert_eq!(r[0], (0., 0.));
            v.undo(cx);v.undo(cx);
            assert!(v.pres.slides[0].animations.effects.is_empty(), "each step undoes");
        });
        // Esc cancels a draft.
        view.update_in(cx, |v, w, cx| { v.selected = Some(0); v.start_path_draw(false, w, cx); });
        cx.simulate_keystrokes("escape");
        view.update(cx, |v, _| { assert!(!v.drawing_path()); assert!(v.pres.slides[0].animations.effects.is_empty()); });
    }
}
