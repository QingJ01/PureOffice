//! 设计 / 切换: slide size, per-slide background, transitions and 自动换片.

use super::SlidesView;
use gpui::{prelude::FluentBuilder, *};
use pureoffice_slides::{Direction, Transition, TransitionKind};
use std::time::Duration;

/// 幻灯片大小 presets in EMU: (zh, en, cx, cy).
pub(super) const SIZES: [(&str, &str, i64, i64); 4] = [
    ("宽屏 16:9", "Widescreen 16:9", 12_192_000, 6_858_000),
    ("标准 4:3", "Standard 4:3", 9_144_000, 6_858_000),
    ("16:10", "16:10", 10_972_800, 6_858_000),
    ("A4 纸张", "A4 paper", 9_906_000, 6_858_000),
];

pub(super) fn kind_name(k: TransitionKind) -> (&'static str, &'static str) {
    match k {
        TransitionKind::None => ("无", "None"),
        TransitionKind::Cut => ("切出", "Cut"),
        TransitionKind::Fade => ("淡入", "Fade"),
        TransitionKind::Wipe => ("擦除", "Wipe"),
        TransitionKind::Push => ("推进", "Push"),
        TransitionKind::Cover => ("覆盖", "Cover"),
        TransitionKind::Split => ("分割", "Split"),
        TransitionKind::Zoom => ("缩放", "Zoom"),
    }
}

impl SlidesView {
    fn slide_edit_allowed(&mut self, cx: &mut Context<Self>) -> bool {
        !self.editing && self.show.is_none() && !self.master_mode_blocked(cx) && self.current < self.pres.slides.len()
    }

    pub fn transition(&self) -> Transition { self.pres.slides.get(self.current).map(|s| s.transition).unwrap_or_default() }

    /// Changes the current slide's 切换 (one undo step).
    pub fn set_transition(&mut self, f: impl FnOnce(&mut Transition), cx: &mut Context<Self>) {
        if !self.slide_edit_allowed(cx) { return; }
        let mut t = self.transition();
        f(&mut t);
        if t.kind == TransitionKind::Split && matches!(t.dir, Direction::Right) { t.dir = Direction::Left; }
        if t.kind == TransitionKind::Split && matches!(t.dir, Direction::Down) { t.dir = Direction::Up; }
        if t == self.transition() { return; }
        self.checkpoint();
        self.pres.slides[self.current].transition = t;
        self.changed(cx);
    }

    /// 应用到全部: every slide takes the current slide's transition and timing.
    pub fn transition_to_all(&mut self, cx: &mut Context<Self>) {
        if !self.slide_edit_allowed(cx) { return; }
        let t = self.transition();
        if self.pres.slides.iter().all(|s| s.transition == t) { return; }
        self.checkpoint();
        for s in &mut self.pres.slides { if s.transition != t { s.transition = t; s.dirty = true; } }
        self.changed(cx);
    }

    /// 背景颜色 of the current slide; None goes back to the layout's background.
    pub fn set_slide_background(&mut self, c: Option<u32>, all: bool, cx: &mut Context<Self>) {
        if !self.slide_edit_allowed(cx) { return; }
        let range = if all { 0..self.pres.slides.len() } else { self.current..self.current + 1 };
        if self.pres.slides[range.clone()].iter().all(|s| s.bg == c) { return; }
        self.checkpoint();
        for s in &mut self.pres.slides[range] { if s.bg != c { s.bg = c; s.bg_dirty = true; s.dirty = true; } }
        self.changed(cx);
    }

    /// 背景 › 应用到全部: the current slide's own background on every slide.
    pub fn background_to_all(&mut self, cx: &mut Context<Self>) {
        let c = self.pres.slides.get(self.current).and_then(|s| s.bg);
        self.set_slide_background(c, true, cx);
    }

    /// 幻灯片大小: scales the content to the new frame.
    pub fn resize_slides(&mut self, w: i64, h: i64, cx: &mut Context<Self>) {
        if !self.slide_edit_allowed(cx) || self.pres.size == (w, h) { return; }
        self.checkpoint();
        self.pres.resize(w, h);
        self.selected = None;
        self.extra_sel.clear();
        self.changed(cx);
    }

    pub fn size_is(&self, w: i64, h: i64) -> bool { self.pres.size == (w, h) }

    /// 排练计时: a show from the first slide that times each slide; when it
    /// ends the times become the slides' 自动换片 (one undo step).
    pub fn rehearse(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.show.is_some() { return; }
        self.rehearsal = Some((vec![0.; self.pres.slides.len()], None));
        self.start_show(0, window, cx);
        if self.show.is_none() { self.rehearsal = None; }
    }

    /// Called on every slide 放映 enters: books the time of the one it left.
    pub(super) fn rehearsal_enter(&mut self, slide: Option<usize>) {
        let Some((times, open)) = &mut self.rehearsal else { return };
        if let Some((prev, at)) = open.take() && let Some(t) = times.get_mut(prev) { *t += at.elapsed().as_secs_f32(); }
        *open = slide.map(|i| (i, std::time::Instant::now()));
    }

    /// The show ended: keep the rehearsed times (whole seconds, at least 1).
    pub(super) fn rehearsal_finish(&mut self, cx: &mut Context<Self>) {
        self.rehearsal_enter(None);
        let Some((times, _)) = self.rehearsal.take() else { return };
        if times.iter().all(|t| *t <= 0.) || times.len() != self.pres.slides.len() { return; }
        self.checkpoint();
        for (s, t) in self.pres.slides.iter_mut().zip(times) {
            if t > 0. { s.transition.advance = Some(t.round().max(1.)); s.dirty = true; }
        }
        self.dirty = true;
        self.note = Some(crate::settings::tr("已按排练时间设置自动换片（可撤销）", "Rehearsed timings set as each slide's advance time (undoable)").into());
        cx.emit(crate::office::DocViewEvent::Changed);
        cx.notify();
    }

    /// 循环放映 on or off (a deck setting, one undo step).
    pub fn toggle_loop_show(&mut self, cx: &mut Context<Self>) {
        if self.show.is_some() || self.master_mode_blocked(cx) { return; }
        self.checkpoint();
        let on = !self.pres.loop_show();
        self.pres.set_loop_show(on);
        self.changed(cx);
    }

    pub fn current_hidden(&self) -> bool { self.pres.slides.get(self.current).is_some_and(|s| s.hidden) }

    /// 隐藏幻灯片: the current slide is skipped in 放映 (still edited and printed).
    pub fn toggle_hidden(&mut self, cx: &mut Context<Self>) {
        if !self.slide_edit_allowed(cx) { return; }
        self.checkpoint();
        let s = &mut self.pres.slides[self.current];
        s.hidden = !s.hidden;
        self.changed(cx);
    }

    /// The first slide 放映 shows when starting at `from`: hidden ones are
    /// skipped unless every slide is hidden.
    pub(super) fn first_visible(&self, from: usize) -> usize {
        (from..self.pres.slides.len()).find(|&i| !self.pres.slides[i].hidden).unwrap_or(from)
    }

    /// 自动换片: after the slide's time (plus its transition), step on —
    /// through any remaining builds, then to the next slide. 排练计时 sets
    /// new times, so the old ones don't run in it.
    pub(super) fn schedule_advance(&mut self, cx: &mut Context<Self>) {
        self.advance_token = self.advance_token.wrapping_add(1);
        let (Some(i), Some(win)) = (self.show, self.show_window) else { return };
        if self.rehearsal.is_some() { return; }
        let t = self.pres.slides.get(i).map(|s| s.transition).unwrap_or_default();
        let Some(secs) = t.advance else { return };
        let token = self.advance_token;
        let wait = secs.max(0.) + if t.kind == TransitionKind::None { 0. } else { t.speed.clamp(0.15, 2.0) };
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_secs_f32(wait)).await;
            for _ in 0..200 {
                let go = this.update(cx, |v, _| v.show == Some(i) && v.advance_token == token).unwrap_or(false);
                if !go { return; }
                let owner = this.clone();
                let _ = win.update(cx, |_, w, cx| { let _ = owner.update(cx, |v, cx| v.navigate_show("right", w, cx)); });
                if this.update(cx, |v, _| v.show != Some(i)).unwrap_or(true) { return; }
                cx.background_executor().timer(Duration::from_millis(600)).await;
            }
        })
        .detach();
    }
}

impl SlidesView {
    /// 幻灯片浏览: every slide as a card; click picks, double-click opens it.
    pub fn toggle_sorter(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.master_mode_blocked(cx) { return; }
        self.end_edit(window, cx);
        if self.editing { return; }
        self.sorter = !self.sorter;
        self.selected = None;
        self.extra_sel.clear();
        window.focus(&self.focus);
        cx.notify();
    }

    /// 导出为图片: the current slide as a 1920-pixel-wide PNG (what 放映
    /// shows after every animation, the same painting as PDF export).
    pub fn export_slide_image(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.end_edit(window, cx);
        if self.editing || self.master_mode_blocked(cx) { return; }
        let doc = crate::export_pdf::slides_doc(&self.pres);
        let (ix, w_pt) = (self.current, doc.w.max(1.));
        let dir = dirs::download_dir().or_else(dirs::home_dir).unwrap_or_default();
        let rx = cx.prompt_for_new_path(&dir, Some(&crate::localized_format!("幻灯片{}.png", "Slide{}.png", ix + 1)));
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(dest))) = rx.await else { return };
            let saved = cx.background_executor().spawn(async move {
                let pdf = pureoffice_pdf::Pdf::open(pureoffice_core::pdf::render(&doc).map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
                let bm = pdf.render(ix, 1920. / w_pt).ok_or("render failed")?;
                let img = image::RgbaImage::from_raw(bm.width, bm.height, bm.rgba).ok_or("bad bitmap")?;
                img.save_with_format(&dest, image::ImageFormat::Png).map_err(|e| e.to_string())
            }).await;
            let _ = this.update(cx, |v, cx| {
                v.note = Some(match saved { Ok(()) => crate::settings::tr("已导出图片", "Image exported").into(), Err(e) => crate::localized_format!("导出图片失败：{}", "Couldn't export the image: {}", e).into() });
                cx.notify();
            });
        }).detach();
    }

    /// Keys the sorter takes before the editor's: Delete removes the slide,
    /// Enter / Escape go back to the normal view.
    pub(super) fn sorter_key(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) -> bool {
        match key {
            "delete" | "backspace" => self.delete_slide(cx),
            "enter" | "escape" => { self.sorter = false; window.focus(&self.focus); cx.notify(); }
            _ => return false,
        }
        true
    }

    pub(super) fn sorter_el(&mut self, cx: &mut Context<Self>) -> AnyElement {
        const CARD_W: f32 = 220.;
        let accent = crate::fluent::accent(pureoffice_opc::Family::Slides);
        let ts = CARD_W / self.pres.size.0.max(1) as f32;
        let cards: Vec<AnyElement> = (0..self.pres.slides.len()).map(|i| {
            let on = i == self.current;
            let hidden = self.pres.slides[i].hidden;
            let t = self.pres.slides[i].transition;
            div().id(("sorter-card", i)).flex().flex_col().gap(px(4.)).cursor_pointer()
                .on_click(cx.listener(move |v, e: &ClickEvent, window, cx| {
                    if v.current != i { v.current = i; v.clear_animation_selection(); }
                    if e.click_count() >= 2 { v.sorter = false; }
                    window.focus(&v.focus);
                    cx.notify();
                }))
                .child(div().rounded(px(4.)).border_2().border_color(if on { accent } else { gpui::transparent_black() }).child(div().border_1().border_color(crate::fluent::divider()).when(hidden, |d| d.opacity(0.45)).child(super::draw::slide(self, i, ts, false))))
                .child(div().flex().justify_between().text_size(px(11.)).text_color(if on { accent } else { crate::fluent::text_secondary() })
                    .child(div().when(hidden, |d| d.line_through()).child((i + 1).to_string()))
                    .child(div().child(match (t.kind != TransitionKind::None, t.advance) {
                        (_, Some(a)) => crate::localized_format!("{} 秒", "{} s", a),
                        (true, None) => crate::settings::tr(kind_name(t.kind).0, kind_name(t.kind).1).to_string(),
                        _ => String::new(),
                    })))
                .into_any_element()
        }).collect();
        div().id("slide-sorter").size_full().overflow_y_scroll().bg(crate::fluent::window_bg()).p(px(24.)).child(div().flex().flex_wrap().gap(px(20.)).children(cards)).into_any_element()
    }
}

/// Mask rectangles (x, y, w, h) that hide the parts of the new slide not yet
/// revealed by 分割 / 缩放 at progress `p`.
pub(super) fn reveal_masks(kind: TransitionKind, dir: Direction, w: f32, h: f32, p: f32) -> Vec<(f32, f32, f32, f32)> {
    match kind {
        TransitionKind::Split if matches!(dir, Direction::Left | Direction::Right) => {
            let open = w * p / 2.;
            vec![(0., 0., w / 2. - open, h), (w / 2. + open, 0., w / 2. - open, h)]
        }
        TransitionKind::Split => {
            let open = h * p / 2.;
            vec![(0., 0., w, h / 2. - open), (0., h / 2. + open, w, h / 2. - open)]
        }
        TransitionKind::Zoom => {
            let (bw, bh) = (w * p, h * p);
            let (x0, y0) = ((w - bw) / 2., (h - bh) / 2.);
            vec![(0., 0., w, y0), (0., y0 + bh, w, y0), (0., y0, x0, bh), (x0 + bw, y0, x0, bh)]
        }
        _ => vec![],
    }
}

#[cfg(test)]
mod tests {
    use super::{SlidesView, reveal_masks};
    use pureoffice_slides::{Direction, Presentation, TransitionKind};
    use std::time::Duration;

    #[gpui::test]
    fn rehearsing_waits_for_the_presenter_not_the_old_timings(cx: &mut gpui::TestAppContext) {
        let mut p = Presentation::new();
        while p.slides.len() < 3 { p.add_slide(Some(p.slides.len() - 1), None); }
        for s in &mut p.slides { s.transition.advance = Some(5.); }
        let (view, cx) = cx.add_window_view(|window, cx| SlidesView::build(p, None, "Rehearse".into(), window, cx));
        let wait = |cx: &mut gpui::VisualTestContext, secs: u64| { cx.executor().advance_clock(Duration::from_secs(secs)); cx.run_until_parked(); };
        // An ordinary show steps on by itself.
        view.update_in(cx, |v, w, cx| v.start_show(0, w, cx));
        wait(cx, 6);
        view.update_in(cx, |v, w, cx| { assert_eq!(v.show, Some(1)); v.navigate_show("escape", w, cx); });
        // Rehearsing stays on each slide however long it takes.
        view.update_in(cx, |v, w, cx| v.rehearse(w, cx));
        wait(cx, 60);
        view.update_in(cx, |v, w, cx| {
            assert_eq!(v.show, Some(0));
            v.navigate_show("right", w, cx);
        });
        wait(cx, 60);
        view.update_in(cx, |v, w, cx| {
            assert_eq!(v.show, Some(1));
            // The clock here is the real one: book 12 s for the second slide.
            v.rehearsal.as_mut().unwrap().0[1] = 12.;
            v.navigate_show("escape", w, cx);
            assert_eq!(v.pres.slides.iter().map(|s| s.transition.advance).collect::<Vec<_>>(), [Some(1.), Some(12.), Some(5.)], "a slide not reached keeps its time");
        });
        // The new times run in the next show.
        view.update_in(cx, |v, w, cx| v.start_show(1, w, cx));
        wait(cx, 6);
        view.read_with(cx, |v, _| assert_eq!(v.show, Some(1)));
        wait(cx, 7);
        view.read_with(cx, |v, _| assert_eq!(v.show, Some(2)));
    }

    #[test]
    fn reveal_masks_open_from_the_centre() {
        let m = reveal_masks(TransitionKind::Split, Direction::Left, 100., 50., 0.5);
        assert_eq!(m, vec![(0., 0., 25., 50.), (75., 0., 25., 50.)]);
        let full = reveal_masks(TransitionKind::Zoom, Direction::Left, 100., 50., 1.);
        assert!(full.iter().all(|r| r.2 <= 0. || r.3 <= 0.), "nothing hidden at the end");
        let start = reveal_masks(TransitionKind::Zoom, Direction::Left, 100., 50., 0.);
        let hidden: f32 = start.iter().map(|r| r.2 * r.3).sum();
        assert!((hidden - 5000.).abs() < 0.01, "everything hidden at the start");
    }
}
