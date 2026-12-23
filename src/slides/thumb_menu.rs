//! Right-click menu of a slide in the thumbnail rail.

use super::SlidesView;
use crate::fluent;
use gpui::{prelude::FluentBuilder, *};

impl SlidesView {
    /// Right-click on thumbnail `i`: that slide is shown, its menu at the pointer.
    pub(super) fn open_thumb_menu(&mut self, i: usize, at: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        self.end_edit(window, cx);
        if self.editing || self.master_mode { return; }
        self.go_to_slide(i);
        self.clear_sel();
        window.focus(&self.focus);
        self.ext.thumb_menu = Some(at);
        cx.notify();
    }

    pub(super) fn thumb_menu_el(&self, window: &Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let at = self.ext.thumb_menu.filter(|_| !self.master_mode)?;
        let vp = window.viewport_size();
        let group: SharedString = "slide-menu".into();
        let close = |v: &mut Self, cx: &mut Context<Self>| { v.ext.thumb_menu = None; cx.notify(); };
        let backdrop = deferred(anchored().position_mode(AnchoredPositionMode::Window).position(point(px(0.), px(0.))).child(
            div().id("slide-menu-backdrop").occlude().w(vp.width).h(vp.height).on_mouse_down(MouseButton::Left, cx.listener(move |v, _, _, cx| close(v, cx))).on_mouse_down(MouseButton::Right, cx.listener(move |v, _, _, cx| close(v, cx))),
        )).with_priority(1);
        type Run = fn(&mut SlidesView, &mut Window, &mut Context<SlidesView>);
        let n = self.pres.slides.len();
        let starts = self.pres.slides[self.current].section.is_some();
        let within = self.pres.section_of(self.current).is_some();
        let hidden = self.current_hidden();
        let groups: Vec<Vec<(&str, &str, bool, Run)>> = vec![
            vec![
                ("新建幻灯片", "New slide", true, |v, _, cx| v.new_slide(cx)),
                ("复制幻灯片", "Duplicate slide", true, |v, _, cx| v.duplicate_slide(cx)),
                ("删除幻灯片", "Delete slide", n > 1, |v, _, cx| v.delete_slide(cx)),
            ],
            vec![
                ("上移", "Move up", self.current > 0, |v, _, cx| v.move_slide(true, cx)),
                ("下移", "Move down", self.current + 1 < n, |v, _, cx| v.move_slide(false, cx)),
            ],
            vec![
                (if starts { "重命名节…" } else { "新增节…" }, if starts { "Rename section…" } else { "Add section…" }, true, |v, w, cx| v.open_section_dialog(w, cx)),
                ("删除节", "Remove section", within, |v, _, cx| v.remove_section(cx)),
            ],
            vec![(if hidden { "取消隐藏幻灯片" } else { "隐藏幻灯片" }, if hidden { "Unhide slide" } else { "Hide slide" }, true, |v, _, cx| v.toggle_hidden(cx))],
        ];
        let mut ix = 0usize;
        let mut rows = vec![];
        for (g, items) in groups.into_iter().enumerate() {
            if g > 0 { rows.push(crate::fd::divider().my(px(4.)).into_any_element()); }
            for (zh, en, enabled, run) in items {
                let i = ix;
                ix += 1;
                rows.push(crate::ui::menu_row(("slide-menu", i), group.clone()).debug_selector(move || format!("slide-menu-{i}")).when(!enabled, |e| e.opacity(0.4))
                    .child(div().text_size(px(13.)).whitespace_nowrap().text_color(fluent::text()).child(crate::settings::tr(zh, en)))
                    .on_click(cx.listener(move |v, _, w, cx| { v.ext.thumb_menu = None; if enabled { run(v, w, cx); } cx.notify(); }))
                    .into_any_element());
            }
        }
        let panel = deferred(anchored().position(at).snap_to_window_with_margin(px(8.)).child(
            div().id("slide-menu").occlude().bg(fluent::surface()).border_1().border_color(fluent::divider()).rounded(px(8.)).shadow_lg().py(px(4.)).w(px(180.)).children(rows),
        )).with_priority(2);
        Some(div().absolute().size(px(0.)).child(backdrop).child(panel).into_any_element())
    }
}

#[cfg(test)]
mod tests {
    use super::SlidesView;
    use gpui::{Modifiers, MouseButton, TestAppContext, px, size};
    use pureoffice_slides::Presentation;

    /// The menu acts on the slide under the pointer; Escape and a click beside it close it.
    #[gpui::test]
    fn right_clicking_a_thumbnail_opens_its_slide_menu(cx: &mut TestAppContext) {
        cx.update(crate::input::bind_keys);
        let mut pres = Presentation::new();
        for _ in 0..2 { pres.add_slide(None, None); }
        pres.set_section(2, Some("Object Lab"));
        let (view, cx) = cx.add_window_view(|window, cx| SlidesView::build(pres, None, "menu".into(), window, cx));
        cx.simulate_resize(size(px(1200.), px(900.)));
        let draw = |cx: &mut gpui::VisualTestContext| { cx.update(|window, app| window.draw(app).clear()); };
        let open = |i: &'static str, cx: &mut gpui::VisualTestContext| {
            draw(cx);
            let at = cx.debug_bounds(i).unwrap().center();
            cx.simulate_mouse_down(at, MouseButton::Right, Modifiers::default());
            cx.simulate_mouse_up(at, MouseButton::Right, Modifiers::default());
            draw(cx);
        };
        let pick = |i: &'static str, cx: &mut gpui::VisualTestContext| { let at = cx.debug_bounds(i).unwrap().center(); cx.simulate_click(at, Modifiers::default()); draw(cx); };
        let names = |v: &SlidesView| v.pres.slides.iter().map(|s| s.section.as_ref().map(|s| s.0.clone())).collect::<Vec<_>>();
        // 上移 of the last slide, a section of its own: the section goes along.
        open("slide-thumb-2", cx);
        view.update(cx, |v, _| assert!(v.current == 2 && v.ext.thumb_menu.is_some()));
        pick("slide-menu-3", cx);
        view.update(cx, |v, _| { assert!(v.ext.thumb_menu.is_none()); assert_eq!((v.current, names(v)), (1, vec![None, Some("Object Lab".into()), None])); });
        open("slide-thumb-0", cx);
        pick("slide-menu-1", cx);
        view.update(cx, |v, _| assert_eq!((v.current, v.pres.slides.len()), (1, 4)));
        // 上移 is off for the first slide.
        open("slide-thumb-0", cx);
        pick("slide-menu-3", cx);
        view.update(cx, |v, _| assert_eq!((v.current, names(v)), (0, vec![None, None, Some("Object Lab".into()), None])));
        open("slide-thumb-1", cx);
        pick("slide-menu-7", cx);
        view.update(cx, |v, _| assert!(v.pres.slides[1].hidden));
        open("slide-thumb-1", cx);
        cx.simulate_keystrokes("escape");
        view.update(cx, |v, _| assert!(v.ext.thumb_menu.is_none() && v.pres.slides.len() == 4));
    }
}
