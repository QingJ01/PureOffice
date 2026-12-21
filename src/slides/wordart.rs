//! 插入 › 艺术字, 形状格式 › 艺术字样式 (outline, shadow, glow, reflection,
//! 转换) and 开始 › 文字方向. Each change is one undo step on the selected
//! text boxes.

use super::SlidesView;
use gpui::*;
use pureoffice_slides::art::{TextArt, Vert, WARPS, presets};
use pureoffice_slides::{Para, Run, Shape, TextBody};

impl SlidesView {
    /// The text of the selected boxes (the edited one, or the selection).
    fn text_targets(&self) -> Vec<usize> {
        let mut out: Vec<usize> = self.selected.into_iter().chain(self.extra_sel.iter().copied()).collect();
        out.sort_unstable();out.dedup();
        out.retain(|&i| self.active_shape(i).is_some_and(|s| s.text.is_some()));out
    }

    pub fn has_text_selected(&self) -> bool { !self.text_targets().is_empty() }

    /// One undo step over every selected text body.
    fn edit_bodies(&mut self, f: impl Fn(&mut TextBody), cx: &mut Context<Self>) {
        let targets = self.text_targets();if targets.is_empty() { return; }
        self.checkpoint();
        for i in targets { if let Some(s) = self.active_shape_mut(i) && let Some(t) = &mut s.text { f(t); s.dirty = true; } }
        self.changed(cx);
    }

    /// The selected box's look, for checked menu rows.
    pub fn text_art(&self) -> Option<TextBody> { self.text_targets().first().and_then(|&i| self.active_shape(i)).and_then(|s| s.text.clone()) }

    /// 插入艺术字 with style `i`, its text selected for typing over.
    pub fn insert_wordart(&mut self, i: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.end_edit(window, cx);if self.editing || self.master_mode { return; }
        let Some((_, _, colour, art)) = presets().into_iter().nth(i) else { return };
        self.checkpoint();self.clear_curve_mode();
        let (w, h) = self.pres.size;let id = self.next_shape_id();
        let (sw, sh) = (w * 3 / 5, h / 5);
        let mut s = Shape::new(id, &format!("TextBox {id}"), "rect", ((w - sw) / 2, (h - sh) / 2, sw, sh));
        let run = Run { text: crate::settings::tr("请在此放置您的文字", "Your text here").into(), size: Some(54.), bold: true, color: Some(colour), ..Default::default() };
        s.text = Some(TextBody { paras: vec![Para { runs: vec![run], def_size: 54., align: pureoffice_slides::Align::Center, ..Default::default() }], anchor: pureoffice_slides::Anchor::Middle, scale: 1., font: pureoffice_slides::Hint(self.pres.theme.major_font.clone()), art: Some(art), warp: Some("textNoShape".into()), ..Default::default() });
        if let Some(v) = self.active_vec_mut() { v.push(s); self.selected = Some(v.len() - 1); self.extra_sel.clear(); }
        self.changed(cx);
        self.begin_edit(window, cx);
    }

    /// 艺术字样式 `i` on the selected text: its colour and effects.
    pub fn apply_wordart(&mut self, i: usize, cx: &mut Context<Self>) {
        let Some((_, _, colour, art)) = presets().into_iter().nth(i) else { return };
        self.edit_bodies(move |t| { t.art = Some(art.clone()); for r in t.paras.iter_mut().flat_map(|p| &mut p.runs) { r.color = Some(colour); } }, cx);
    }

    /// 清除艺术字: plain text again (the warp goes too).
    pub fn clear_wordart(&mut self, cx: &mut Context<Self>) { self.edit_bodies(|t| { t.art = None; t.warp = None; }, cx); }

    /// Changes the effects; a box left with none stops being 艺术字.
    pub fn set_text_art(&mut self, f: impl Fn(&mut TextArt), cx: &mut Context<Self>) {
        self.edit_bodies(move |t| { let mut a = t.art.clone().unwrap_or_default(); f(&mut a); t.art = (a != TextArt::default()).then_some(a); }, cx);
    }

    /// 转换: `a:prstTxWarp` (textNoShape: none).
    pub fn set_warp(&mut self, warp: &'static str, cx: &mut Context<Self>) { self.edit_bodies(move |t| t.warp = (warp != "textNoShape" || t.art.is_some()).then(|| warp.to_string()), cx); }

    /// 文字方向.
    pub fn set_vert(&mut self, v: Vert, cx: &mut Context<Self>) { self.edit_bodies(move |t| t.vert = v, cx); }
    pub fn text_vert(&self) -> Option<Vert> { self.text_art().map(|t| t.vert) }
}

/// Menu rows.
pub(super) fn wordart_items(insert: bool) -> Vec<crate::ribbon::Item<SlidesView>> {
    presets().into_iter().enumerate().map(|(i, (zh, en, colour, _))| {
        let mut item = crate::ribbon::Item::text(crate::settings::tr(zh, en), None, move |v: &mut SlidesView, w, cx| if insert { v.insert_wordart(i, w, cx) } else { v.apply_wordart(i, cx) });
        item.swatch = Some(colour);item
    }).collect()
}
pub(super) fn warp_items() -> Vec<crate::ribbon::Item<SlidesView>> {
    WARPS.iter().map(|&(name, zh, en)| crate::ribbon::Item::new(zh, en, Some("text_t"), move |v: &mut SlidesView, _, cx| v.set_warp(name, cx))).collect()
}

#[cfg(test)]
mod tests {
    use super::super::SlidesView;
    use gpui::{TestAppContext, VisualTestContext};
    use pureoffice_slides::{Presentation, art::Vert};

    fn draw(cx: &mut VisualTestContext) { cx.update(|window, app| window.draw(app).clear()); }

    #[gpui::test]
    fn word_art_is_inserted_styled_and_saved(cx: &mut TestAppContext) {
        let (view, cx) = cx.add_window_view(|window, cx| SlidesView::build(Presentation::new(), None, "Art".into(), window, cx));
        cx.simulate_resize(gpui::size(gpui::px(1400.), gpui::px(900.)));
        view.update_in(cx, |v, w, cx| {
            let n = v.pres.slides[0].shapes.len();
            v.insert_wordart(2, w, cx);
            assert_eq!(v.pres.slides[0].shapes.len(), n + 1);
            assert!(v.rich.is_some(), "the new text is ready to type over");
            v.end_edit(w, cx);
            v.set_warp("textWave1", cx);
            v.set_text_art(|a| { a.reflection = true; a.glow = Some(0xFFC000); }, cx);
            v.set_vert(Vert::Vert270, cx);
            let t = v.pres.slides[0].shapes[n].text.clone().unwrap();
            assert_eq!(t.warp.as_deref(), Some("textWave1"));
            assert!(t.art.as_ref().is_some_and(|a| a.reflection && a.glow == Some(0xFFC000) && a.gradient.is_some()));
            assert_eq!(t.vert, Vert::Vert270);
            let back = Presentation::open(&v.pres.clone().save().unwrap()).unwrap();
            let b = back.slides[0].shapes[n].text.clone().unwrap();
            assert_eq!((b.art, b.warp, b.vert), (t.art.clone(), t.warp.clone(), t.vert));
            v.undo(cx);v.undo(cx);
            assert!(v.pres.slides[0].shapes[n].text.as_ref().unwrap().art.as_ref().is_some_and(|a| !a.reflection), "each change undoes on its own");
            v.selected = Some(n);v.clear_wordart(cx);
            assert!(v.pres.slides[0].shapes[n].text.as_ref().is_some_and(|t| t.art.is_none() && t.warp.is_none()));
        });
        draw(cx);
    }
}
