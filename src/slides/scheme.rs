//! 设计 › 主题 / 颜色 / 字体: the theme gallery and scheme menus.

use super::SlidesView;
use crate::fluent;
use crate::ui::TipExt;
use crate::ribbon::{Item, Items};
use gpui::*;
use pureoffice_slides::themes::{self, Background, COLOR_SCHEMES, FONT_SCHEMES, THEMES};
use std::rc::Rc;

fn tr(zh: &'static str, en: &'static str) -> &'static str { crate::settings::tr(zh, en) }

/// The colour a theme preview's background shows.
fn preview_bg(t: &themes::Theme) -> u32 {
    let c = COLOR_SCHEMES[t.colors].colors;
    let mix = |a: u32, k: f32| { let ch = |s: u32| (((a >> s) & 0xFF) as f32 * k + 255. * (1. - k)).round() as u32; ch(16) << 16 | ch(8) << 8 | ch(0) };
    match (t.background, t.dark) {
        (Background::Bg1, false) => c[1], (Background::Bg1, true) => c[0],
        (Background::Bg2, false) => c[3], (Background::Bg2, true) => c[2],
        (Background::Tint(slot), _) => mix(c[themes::SLOTS.iter().position(|s| *s == slot).unwrap_or(4)], 0.1),
    }
}

impl SlidesView {
    /// Runs a theme change (it rewrites and rereads the deck) as one undo step.
    fn retheme(&mut self, window: &mut Window, cx: &mut Context<Self>, f: impl FnOnce(&mut pureoffice_slides::Presentation) -> Result<(), String>) {
        self.end_edit(window, cx);if self.editing || self.show.is_some() { return; }
        self.checkpoint();
        match f(&mut self.pres) {
            Ok(()) => { self.images.clear();self.notes_for = None;self.note = None;self.current = self.current.min(self.pres.slides.len().saturating_sub(1));self.changed(cx); }
            Err(e) => { if let Some(before) = self.undo.pop() { self.pres = before; } self.note = Some(crate::localized_format!("无法更改主题：{}", "Can't change the theme: {}", e).into());cx.notify(); }
        }
    }

    pub fn apply_theme(&mut self, i: usize, window: &mut Window, cx: &mut Context<Self>) { let t = THEMES[i]; self.retheme(window, cx, |p| p.apply_theme(&t)); }
    pub fn set_color_scheme(&mut self, i: usize, window: &mut Window, cx: &mut Context<Self>) { let s = COLOR_SCHEMES[i]; self.retheme(window, cx, |p| p.set_color_scheme(&s)); }
    pub fn set_font_scheme(&mut self, i: usize, window: &mut Window, cx: &mut Context<Self>) { let f = FONT_SCHEMES[i]; self.retheme(window, cx, |p| p.set_font_scheme(&f)); }

    /// The built-in theme the deck matches (colours and fonts), for the gallery's ring.
    pub fn current_theme(&self) -> Option<usize> {
        let colors = self.pres.color_scheme();
        THEMES.iter().position(|t| COLOR_SCHEMES[t.colors].colors == colors && FONT_SCHEMES[t.fonts].minor.1 == self.pres.theme.minor_font && t.dark == self.pres.dark_theme())
    }

    /// The 主题 gallery in the Ribbon: one tile per built-in theme.
    pub(super) fn theme_gallery(&self, cx: &mut Context<Self>) -> AnyElement {
        let current = self.current_theme();
        let tiles = THEMES.iter().enumerate().map(|(i, t)| {
            let c = COLOR_SCHEMES[t.colors].colors;let (bg, ink) = (preview_bg(t), if t.dark { c[1] } else { c[0] });
            let font = crate::fonts::family(FONT_SCHEMES[t.fonts].major.1).unwrap_or(crate::theme::UI_FONT);
            div().id(("sl-theme-tile", i)).debug_selector(move || format!("sl-theme-{i}")).w(px(58.)).h(px(44.)).flex_none().rounded(px(3.)).overflow_hidden().cursor_pointer()
                .border_2().border_color(if current == Some(i) { fluent::accent(pureoffice_opc::Family::Slides) } else { fluent::divider() })
                .hover(|d| d.border_color(fluent::text_secondary()))
                .bg(rgb(bg)).flex().flex_col()
                .child(div().flex_1().pl(px(5.)).flex().items_center().text_size(px(14.)).font_family(font).text_color(rgb(ink)).child("Aa"))
                .child(div().h(px(6.)).flex().children(c[4..10].iter().map(|a| div().flex_1().h_full().bg(rgb(*a)))))
                .tip_label(tr(t.zh, t.en).to_string(), crate::ui::TipSide::Below)
                .on_click(cx.listener(move |v, _, w, cx| v.apply_theme(i, w, cx)))
                .into_any_element()
        });
        div().h_full().flex().items_center().gap(px(4.)).px(px(2.)).children(tiles).into_any_element()
    }
}

pub(super) fn theme_items() -> Items<SlidesView> {
    Rc::new(|_| THEMES.iter().enumerate().map(|(i, t)| Item::text(tr(t.zh, t.en), Some("color"), move |v: &mut SlidesView, w, cx| v.apply_theme(i, w, cx))).collect())
}

pub(super) fn color_items() -> Items<SlidesView> {
    Rc::new(|_| COLOR_SCHEMES.iter().enumerate().map(|(i, s)| Item::text(tr(s.zh, s.en), Some("color"), move |v: &mut SlidesView, w, cx| v.set_color_scheme(i, w, cx))).collect())
}

pub(super) fn font_items() -> Items<SlidesView> {
    Rc::new(|_| FONT_SCHEMES.iter().enumerate().map(|(i, f)| Item::text(format!("{} — {} / {}", tr(f.zh, f.en), f.major.1, f.minor.1), Some("text_font"), move |v: &mut SlidesView, w, cx| v.set_font_scheme(i, w, cx)).font(crate::fonts::family(f.minor.1).unwrap_or(crate::theme::UI_FONT))).collect())
}

#[cfg(test)]
mod tests {
    use super::super::SlidesView;
    use crate::office::DocView;
    use gpui::{AppContext, Context, Entity, IntoElement, Modifiers, ParentElement, Render, Styled, TestAppContext, VisualTestContext, Window, div, px, size};
    use pureoffice_slides::themes::{COLOR_SCHEMES, THEMES};

    struct Host { slides: Entity<SlidesView> }
    impl Render for Host {
        fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let ribbon = self.slides.update(cx, |v, cx| v.ribbon(window, cx).expect("Slides ribbon"));
            div().size_full().flex().flex_col().child(ribbon).child(div().flex_1().child(self.slides.clone()))
        }
    }
    fn draw(cx: &mut VisualTestContext) { cx.update(|window, app| window.draw(app).clear()); }

    #[gpui::test]
    fn the_design_gallery_applies_a_theme_in_one_undo_step(cx: &mut TestAppContext) {
        cx.update(crate::input::bind_keys);
        let (host, cx) = cx.add_window_view(|window, cx| Host { slides: cx.new(|cx| SlidesView::build(pureoffice_slides::Presentation::new(), None, "Theme".into(), window, cx)) });
        let view = host.update(cx, |h, _| h.slides.clone());
        cx.simulate_resize(size(px(1600.), px(1000.)));
        view.update(cx, |v, cx| { v.ribbon.tab = super::super::ribbon::ribbon().tabs.iter().position(|t| t.id == "sl-design").unwrap(); cx.notify(); });
        draw(cx);
        let before = view.update(cx, |v, _| v.pres.color_scheme());
        let dark = THEMES.iter().position(|t| t.dark).unwrap();
        let tile = cx.debug_bounds(Box::leak(format!("sl-theme-{dark}").into_boxed_str())).expect("theme tile");
        cx.simulate_click(tile.center(), Modifiers::default());
        draw(cx);
        view.update(cx, |v, cx| {
            assert_eq!(v.pres.color_scheme(), COLOR_SCHEMES[THEMES[dark].colors].colors);
            assert!(v.pres.dark_theme() && v.dirty);
            assert_eq!(v.current_theme(), Some(dark));
            v.undo(cx);
            assert_eq!(v.pres.color_scheme(), before);
            assert!(!v.pres.dark_theme());
        });
        // The menus switch colours and fonts on their own; both are searchable commands.
        view.update_in(cx, |v, w, cx| { v.set_color_scheme(2, w, cx); v.set_font_scheme(1, w, cx); });
        view.update(cx, |v, _| { assert_eq!(v.pres.color_scheme(), COLOR_SCHEMES[2].colors); assert_eq!(v.pres.theme.minor_font, "微软雅黑"); assert_eq!(v.undo.len(), 2); });
        let ids: Vec<&str> = view.update(cx, |v, _| v.commands().into_iter().map(|c| c.id).collect());
        assert!(ids.contains(&"sl-theme") && ids.contains(&"sl-colors") && ids.contains(&"sl-fonts"));
    }
}
